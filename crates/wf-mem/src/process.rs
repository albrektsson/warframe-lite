//! Locates the running `Warframe.x64.exe` process and reads its session
//! authz straight out of `/proc/[pid]/mem` — the technique validated in issue
//! #52, reimplemented from scratch here. It's found as the game's login
//! response (`{"id":"...",...,"Nonce":...}`) or, before Update 45, as a query
//! string (`?accountId=...&nonce=...`).
//!
//! Read-only per ADR-0001: this module only ever opens `/proc/[pid]/mem` for
//! reading, never writes to it, and never attaches as a tracer — the
//! `PTRACE_MODE_ATTACH` permission check that gates the read is a permission
//! check only, not an actual `ptrace` attach (it never stops the target or
//! sends it a signal).

use std::fs;
use std::io;
use std::ops::Range;
use std::os::unix::fs::FileExt;

use anyhow::{bail, Context, Result};
use memchr::memmem;

/// The process name to look for, as it appears in `/proc/[pid]/cmdline`
/// (Warframe under Proton/Wine keeps its Windows executable name; matching
/// on `cmdline` rather than the 15-byte-truncated `/proc/[pid]/comm` finds it
/// reliably regardless of how the Wine loader names the task).
const PROCESS_NAME: &str = "Warframe.x64.exe";

/// Marker literal preceding the account id.
const MARKER_PREFIX: &str = "?accountId=";
/// Literal separating the account id from the nonce.
const NONCE_SEP: &str = "&nonce=";
/// The account id and nonce as fields of the login response.
const ID_FIELD: &[u8] = br#""id":""#;
const NONCE_FIELD: &[u8] = br#""Nonce":"#;
/// An account id is a Mongo ObjectId: this many hex digits.
const ACCOUNT_ID_LEN: usize = 24;
/// How far apart the two fields may be.
const MAX_FIELD_DISTANCE: usize = 8 << 10;
/// Overlap between memory-scan chunks, so authz straddling a chunk boundary is
/// never missed: the longest [`find_session`] can match, and some.
const OVERLAP: usize = MAX_FIELD_DISTANCE + 256;

/// Memory is read in fixed-size chunks (rather than one allocation per
/// region) so a single huge reserved region can't force a multi-gigabyte
/// allocation.
const CHUNK_SIZE: usize = 4 << 20;
const PAGE_SIZE: u64 = 4096;

/// Session authz extracted from process memory: what DE's inventory endpoint
/// expects as its query string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authz {
    pub account_id: String,
    pub nonce: String,
}

impl Authz {
    /// `?accountId=<id>&nonce=<nonce>` — appended directly to the
    /// `inventory.php` endpoint.
    pub fn query_string(&self) -> String {
        format!("{MARKER_PREFIX}{}{NONCE_SEP}{}", self.account_id, self.nonce)
    }
}

/// Every currently-running pid whose `/proc/[pid]/cmdline` contains
/// [`PROCESS_NAME`] — under Proton a launcher/preloader task can share the
/// game's cmdline without holding its memory, so callers try each candidate
/// rather than assuming the first is the real game process.
pub fn find_pids() -> Result<Vec<i32>> {
    let mut pids = Vec::new();
    for entry in fs::read_dir("/proc").context("reading /proc")? {
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if memmem::find(&cmdline, PROCESS_NAME.as_bytes()).is_some() {
            pids.push(pid);
        }
    }
    if pids.is_empty() {
        bail!("{PROCESS_NAME} is not running — start Warframe first, then retry `mem-scan`");
    }
    pids.sort_unstable();
    Ok(pids)
}

/// One readable region of a process's address space, from `/proc/[pid]/maps`.
type Region = Range<u64>;

/// Parse `/proc/[pid]/maps`, keeping only regions this process may read.
fn readable_regions(pid: i32) -> Result<Vec<Region>> {
    let maps_path = format!("/proc/{pid}/maps");
    let text = fs::read_to_string(&maps_path)
        .with_context(|| format!("reading {maps_path} — is {PROCESS_NAME} still running?"))?;

    let mut regions = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(addr_range), Some(perms)) = (fields.next(), fields.next()) else {
            continue;
        };
        if !perms.starts_with('r') {
            continue;
        }
        let Some((start, end)) = addr_range.split_once('-') else { continue };
        let (Ok(start), Ok(end)) = (u64::from_str_radix(start, 16), u64::from_str_radix(end, 16))
        else {
            continue;
        };
        regions.push(start..end);
    }
    Ok(regions)
}

/// A permission-denied open of `/proc/[pid]/mem` gets a clear, actionable
/// error instead of a bare `io::Error` — the caller shouldn't have to guess
/// that it's a Yama `ptrace_scope`/capability issue.
fn permission_hint(e: std::io::Error, pid: i32) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        anyhow::anyhow!(
            "permission denied opening /proc/{pid}/mem — same-uid memory reads need either \
             `ptrace_scope <= 1` (check `/proc/sys/kernel/yama/ptrace_scope`) or CAP_SYS_PTRACE \
             granted to this binary (`sudo setcap cap_sys_ptrace=+ep <path-to-wf-lite>`)"
        )
    } else {
        anyhow::anyhow!("opening /proc/{pid}/mem: {e}")
    }
}

/// What a scan can find of the session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Session {
    Whole(Authz),
    /// The game has let go of the login response by the time we look, and its
    /// start, where the account id is, tends to be overwritten first.
    /// `nearby_id` is from other data close by: likely the player's own, but
    /// not certain to be.
    NonceOnly { nonce: String, nearby_id: Option<String> },
}

/// Scan `pid`'s memory for the session authz. `saved_account` is the player's
/// account id if it's known, for when only the nonce can be found.
pub fn scan_authz(pid: i32, saved_account: Option<&str>) -> Result<Authz> {
    match scan_session(pid)? {
        Session::Whole(authz) => Ok(authz),
        Session::NonceOnly { nonce, .. } => {
            let account_id = saved_account.map(str::trim).filter(|id| !id.is_empty()).context(
                "found the session token, but not which account it belongs to — save your account id \
                 first (Detect in the window's Settings tab, or `wf-lite detect-account`), then retry",
            )?;
            Ok(Authz { account_id: account_id.to_string(), nonce })
        }
    }
}

/// Scan `pid`'s memory for the player's account id. Verify it before relying on
/// it: it may be from data that is merely close to the session's.
pub fn scan_account_id(pid: i32) -> Result<String> {
    match scan_session(pid)? {
        Session::Whole(authz) => Ok(authz.account_id),
        Session::NonceOnly { nearby_id, .. } => {
            nearby_id.context("found the session token in the game's memory, but no account id with it")
        }
    }
}

/// Scan every readable region of `pid`'s memory for the session and return the
/// first found. Single linear pass, no retry: a scan that finds nothing is a
/// plain error, not something this function retries on its own.
fn scan_session(pid: i32) -> Result<Session> {
    let regions = readable_regions(pid)?;
    let mem = fs::File::open(format!("/proc/{pid}/mem")).map_err(|e| permission_hint(e, pid))?;
    let mut buf = vec![0u8; CHUNK_SIZE];

    let found = regions
        .into_iter()
        .find_map(|region| scan_region(region, &mut buf, |buf, offset| mem.read_at(buf, offset)));
    found.with_context(|| {
        format!(
            "scanned {PROCESS_NAME} (pid {pid}) but found no session marker — make sure you're \
             logged in and have loaded into the orbiter or a mission at least once this session. \
             If you have, a game update may have changed the marker"
        )
    })
}

/// Scan one region with `read_at`, a chunk of `buf`'s size at a time.
fn scan_region(
    region: Region,
    buf: &mut [u8],
    read_at: impl Fn(&mut [u8], u64) -> io::Result<usize>,
) -> Option<Session> {
    let mut offset = region.start;
    // Where the unreadable stretch we're in started, if we're in one.
    let mut gap: Option<u64> = None;
    while offset < region.end {
        let want = buf.len().min((region.end - offset) as usize);
        // A failed or short read is an ordinary outcome: Wine's address space
        // has ranges that `maps` calls readable but aren't fully backed.
        let n = read_at(&mut buf[..want], offset).unwrap_or(0);
        if n == 0 {
            // There may be more after it. Page by page at first, then in steps
            // that grow with the gap, as some are many gigabytes.
            let skipped = offset - *gap.get_or_insert(offset);
            offset += PAGE_SIZE.max(skipped / 256 / PAGE_SIZE * PAGE_SIZE);
            continue;
        }
        gap = None;
        if let Some(session) = find_session(&buf[..n]) {
            return Some(session);
        }
        let reached_end = offset + n as u64 >= region.end;
        offset += if reached_end || n <= OVERLAP { n } else { n - OVERLAP } as u64;
    }
    None
}

/// The first session in `buf`, in either of its forms.
fn find_session(buf: &[u8]) -> Option<Session> {
    find_login_response(buf).or_else(|| find_query_string(buf).map(Session::Whole))
}

/// `{"id":"<account id>",...,"Nonce":<digits>,...}`, or what's left of it.
/// Plenty of other data has an `"id"`, so it only counts as the account's if
/// it's a field of the same object as the nonce.
fn find_login_response(buf: &[u8]) -> Option<Session> {
    memmem::find_iter(buf, NONCE_FIELD).find_map(|nonce_field| {
        let nonce = digits(&buf[nonce_field + NONCE_FIELD.len()..])?;
        let from = nonce_field.saturating_sub(MAX_FIELD_DISTANCE);
        match object_start(&buf[from..nonce_field]) {
            Some(start) => {
                let account_id = own_id(&buf[from + start + 1..nonce_field])?;
                Some(Session::Whole(Authz { account_id, nonce }))
            }
            None => {
                let to = buf.len().min(nonce_field + MAX_FIELD_DISTANCE);
                let ids = |text| memmem::find_iter(text, ID_FIELD).filter_map(move |at| id_at(text, at));
                let nearby_id = ids(&buf[nonce_field..to]).next().or_else(|| ids(&buf[from..nonce_field]).last());
                Some(Session::NonceOnly { nonce, nearby_id })
            }
        }
    })
}

/// Where in `text` the JSON object that is still open at its end starts. `None`
/// if that isn't in the unbroken text leading up to the end.
fn object_start(text: &[u8]) -> Option<usize> {
    let mut closed = 0;
    for (at, byte) in text.iter().enumerate().rev() {
        match byte {
            b'\n' | b'\r' | b'\t' => {}
            0..0x20 => return None,
            b'}' | b']' => closed += 1,
            b'{' | b'[' if closed == 0 => return Some(at),
            b'{' | b'[' => closed -= 1,
            _ => {}
        }
    }
    None
}

/// The account id among `fields`, an object's text so far, leaving out those of
/// objects inside it.
fn own_id(fields: &[u8]) -> Option<String> {
    memmem::find_iter(fields, ID_FIELD).find_map(|at| {
        let count = |brackets: [u8; 2]| fields[..at].iter().filter(|b| brackets.contains(b)).count();
        (count(*b"{[") == count(*b"}]")).then(|| id_at(fields, at)).flatten()
    })
}

/// The account id in the [`ID_FIELD`] at `at`.
fn id_at(text: &[u8], at: usize) -> Option<String> {
    account_id(&text[at + ID_FIELD.len()..], b"\"")
}

/// `?accountId=<account id>&nonce=<digits>`.
fn find_query_string(buf: &[u8]) -> Option<Authz> {
    memmem::find_iter(buf, MARKER_PREFIX.as_bytes()).find_map(|marker| {
        let value = &buf[marker + MARKER_PREFIX.len()..];
        let account_id = account_id(value, NONCE_SEP.as_bytes())?;
        let nonce = digits(&value[ACCOUNT_ID_LEN + NONCE_SEP.len()..])?;
        Some(Authz { account_id, nonce })
    })
}

/// The account id `text` starts with, if `end` follows it.
fn account_id(text: &[u8], end: &[u8]) -> Option<String> {
    let (id, rest) = text.split_at_checked(ACCOUNT_ID_LEN)?;
    (id.iter().all(u8::is_ascii_hexdigit) && rest.starts_with(end))
        .then(|| String::from_utf8_lossy(id).into_owned())
}

/// The digits `text` starts with; `None` if there are none, or they run to its
/// end and so may have been cut off.
fn digits(text: &[u8]) -> Option<String> {
    let len = text.iter().position(|b| !b.is_ascii_digit())?;
    (len > 0).then(|| String::from_utf8_lossy(&text[..len]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "5f1b2c3d4e5f6a7b8c9d0e1f"; //gitleaks:allow
    const OTHER_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaa";

    fn authz(nonce: &str) -> Option<Session> {
        Some(Session::Whole(Authz { account_id: ID.into(), nonce: nonce.into() }))
    }

    fn nonce_only(nonce: &str, nearby_id: Option<&str>) -> Option<Session> {
        Some(Session::NonceOnly { nonce: nonce.into(), nearby_id: nearby_id.map(Into::into) })
    }

    fn login_response() -> String {
        format!(r#"{{"id":"{ID}","DisplayName":"x","Settings":[{{"a":1}}],"Nonce":1234567890,"IRC":[]}}"#)
    }

    #[test]
    fn finds_the_login_response_among_other_data() {
        let hay = format!("\0junk{}\0junk", login_response());
        assert_eq!(find_session(hay.as_bytes()), authz("1234567890"));
    }

    #[test]
    fn finds_the_query_string_of_older_versions() {
        let hay = format!("?accountId=nothex!!! junk ?accountId={ID}&nonce=99 trailing");
        assert_eq!(find_session(hay.as_bytes()), authz("99"));
    }

    #[test]
    fn an_id_from_another_object_is_never_used() {
        for hay in [
            // A nested object's id is closer to the nonce than the account's.
            format!(r#"{{"id":"{ID}","Clan":{{"id":"{OTHER_ID}"}},"Nonce":7}}"#),
            format!(r#"{{"id":"{OTHER_ID}"}} {{"id":"{ID}","Nonce":7}}"#),
        ] {
            assert_eq!(find_session(hay.as_bytes()), authz("7"), "{hay}");
        }
        for hay in [
            format!(r#"{{"id":"{ID}"}},{{"Nonce":7}}"#),
            format!(r#"{{"id":"{ID}","Clan":{{"Nonce":7}}}}"#),
            r#"{"id":"12","Nonce":7}"#.to_string(),
        ] {
            assert_eq!(find_session(hay.as_bytes()), None, "{hay}");
        }
    }

    /// As seen in the game: the first bytes, account id included, are gone.
    #[test]
    fn a_login_response_without_its_start_still_gives_the_nonce() {
        let rest = "\0\0\u{1}\u{2}Name\":\"x\",\"Settings\":[{\"a\":1}],\"Nonce\":7,\"BuildLabel\":\"y\"}";
        assert_eq!(find_session(rest.as_bytes()), nonce_only("7", None));
        // Ids in other data nearby are only ever reported as such.
        let after = format!(r#"{rest}{}{{"id":"{ID}"}}"#, "\0".repeat(700));
        assert_eq!(find_session(after.as_bytes()), nonce_only("7", Some(ID)));
        let before = format!(r#"{{"id":"{OTHER_ID}"}}{{"id":"{ID}"}}{rest}"#);
        assert_eq!(find_session(before.as_bytes()), nonce_only("7", Some(ID)));
    }

    #[test]
    fn a_nonce_that_may_be_cut_off_is_not_used() {
        assert_eq!(find_session(format!(r#"{{"id":"{ID}","Nonce":123"#).as_bytes()), None);
        assert_eq!(find_session(format!("?accountId={ID}&nonce=123").as_bytes()), None);
        assert_eq!(find_session(format!("?accountId={ID}&nonce= ").as_bytes()), None);
    }

    #[test]
    fn query_string_round_trips() {
        let authz = Authz { account_id: "abc123".into(), nonce: "42".into() };
        assert_eq!(authz.query_string(), "?accountId=abc123&nonce=42");
    }

    /// Scan `memory`, mapped at 1 MiB, in chunks of 64 KiB, with the pages in
    /// `holes` unreadable: a read stops at one, or fails if it starts there.
    fn scan(memory: &[u8], holes: Range<u64>) -> Option<Session> {
        const BASE: u64 = 1 << 20;
        let read_at = |buf: &mut [u8], offset: u64| {
            let from = offset - BASE;
            if holes.contains(&(from / PAGE_SIZE)) {
                return Err(io::Error::from_raw_os_error(5));
            }
            let mut end = (from + buf.len() as u64).min(memory.len() as u64);
            if from / PAGE_SIZE < holes.start {
                end = end.min(holes.start * PAGE_SIZE);
            }
            let read = &memory[from as usize..end as usize];
            buf[..read.len()].copy_from_slice(read);
            Ok(read.len())
        };
        scan_region(BASE..BASE + memory.len() as u64, &mut vec![0; 64 << 10], read_at)
    }

    fn memory_with_authz_at(at: usize) -> Vec<u8> {
        let mut memory = vec![0; 512 << 10];
        let text = login_response();
        memory[at..at + text.len()].copy_from_slice(text.as_bytes());
        memory
    }

    #[test]
    fn finds_authz_straddling_chunks() {
        for at in (64 << 10) - 140..(64 << 10) + 5 {
            assert_eq!(scan(&memory_with_authz_at(at), 0..0), authz("1234567890"), "at {at}");
        }
    }

    #[test]
    fn keeps_looking_after_an_unreadable_stretch() {
        let memory = memory_with_authz_at(400 << 10);
        assert_eq!(scan(&memory, 3..4), authz("1234567890"));
        assert_eq!(scan(&memory, 0..90), authz("1234567890"));
        assert_eq!(scan(&memory, 90..128), None);
    }
}

//! The tray, browser and overlay each have a per-user instance lock.
//! There is at most one overlay per
//! user ([`claim`]), and anyone can ask whether it is up ([`overlay_running`])
//! or tell it something ([`send`] a [`Command`]).
//!
//! On the wire a command is one line of plain text over a Unix socket: a bare
//! word, or for `apply-settings` a word and `key=value` tokens.
//!
//! Live-apply is possible because reconfiguring an already-committed
//! `zwlr_layer_shell_v1` surface in place — `set_anchor`/`set_margin`/
//! `set_size` again, followed by another `commit()` — is protocol-correct
//! and needs no surface teardown or Wayland reconnection.

use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::OverlayConfig;

/// Something to tell the running overlay.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Toggle,
    Show,
    Hide,
    /// Copy the best reward on screen to the clipboard.
    Copy,
    /// Swap to curated, hardcoded content — a fixed reward panel and a fixed
    /// fissures panel, cycled — so a settings UI can preview placement/opacity
    /// against every visually-distinct panel state without waiting on a live
    /// reward drop or live fissures.
    ///
    /// Demo mode is a lease, not a latch (#125): the overlay drops it on its
    /// own once no `DemoOn` has arrived for [`DEMO_LEASE`], so a settings UI
    /// must keep re-sending it every [`DEMO_RENEW`] for as long as it wants the
    /// preview. A settings UI that crashes, is killed, or simply stops
    /// rendering (hidden/occluded window getting no frame callbacks) therefore
    /// can't leave the overlay stuck on curated content during real gameplay.
    DemoOn,
    /// End demo mode immediately, resuming whatever the overlay's background
    /// loops have been computing underneath it the whole time.
    DemoOff,
    /// Re-place and re-style the overlay without a restart.
    ApplySettings(LiveOverlaySettings),
    /// Exit.
    Quit,
}

/// The commands that are a bare word on the wire.
const WORDS: [(&str, Command); 7] = [
    ("toggle", Command::Toggle),
    ("show", Command::Show),
    ("hide", Command::Hide),
    ("copy", Command::Copy),
    ("demo-on", Command::DemoOn),
    ("demo-off", Command::DemoOff),
    ("quit", Command::Quit),
];
const APPLY_SETTINGS: &str = "apply-settings";

impl Command {
    /// The command `line` spells, or `None` for anything unknown, malformed or
    /// incomplete — never a partial update.
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        if let Some(settings) = line.strip_prefix(APPLY_SETTINGS) {
            return parse_settings(settings).map(Self::ApplySettings);
        }
        WORDS.into_iter().find(|(word, _)| *word == line).map(|(_, command)| command)
    }
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Self::ApplySettings(settings) = self {
            return write!(f, "{APPLY_SETTINGS} {}", format_settings(settings));
        }
        let word = WORDS.into_iter().find(|(_, command)| command == self).map(|(word, _)| word);
        f.write_str(word.expect("every command but apply-settings is in WORDS"))
    }
}

/// How long one `demo-on` keeps the overlay in demo mode (see [`Command::DemoOn`]).
pub const DEMO_LEASE: std::time::Duration = std::time::Duration::from_secs(3);

/// How often a settings UI re-sends `demo-on` while it wants demo mode held —
/// well inside [`DEMO_LEASE`] so one late frame doesn't drop the preview.
pub const DEMO_RENEW: std::time::Duration = std::time::Duration::from_secs(1);

const SOCKET: &str = "warframe-lite-overlay.sock";
const LOCK: &str = "warframe-lite-overlay.lock";

const TRAY_LOCK: &str = "warframe-lite-tray.lock";
const BROWSER_LOCK: &str = "warframe-lite-browse.lock";
const BROWSER_SOCKET: &str = "warframe-lite-browse.sock";

fn runtime_dir() -> Result<PathBuf> {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(dir) if dir.is_absolute() && dir.is_dir() => Ok(dir),
        _ => crate::cache::cache_dir(),
    }
}

fn try_claim(path: &Path) -> Result<Option<File>> {
    let lock = File::options().create(true).truncate(false).write(true).open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

/// Keep this handle until the tray exits. The kernel releases it even on a crash.
pub fn claim_tray() -> Result<Option<File>> {
    try_claim(&runtime_dir()?.join(TRAY_LOCK))
}

/// Both window launchers share a lock. A second launch queues the desired tab.
pub fn claim_browser(settings: bool) -> Result<Option<(File, UnixDatagram)>> {
    browser_in(&runtime_dir()?, settings)
}

fn browser_in(dir: &Path, settings: bool) -> Result<Option<(File, UnixDatagram)>> {
    let path = dir.join(BROWSER_SOCKET);
    let startup = File::options().create(true).truncate(false).write(true)
        .open(dir.join("warframe-lite-browse.start"))?;
    // Serialize binding with activation, including two simultaneous first launches.
    startup.lock()?;
    if let Some(lock) = try_claim(&dir.join(BROWSER_LOCK))? {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let socket = UnixDatagram::bind(&path)
            .with_context(|| format!("binding {}", path.display()))?;
        socket.set_nonblocking(true)?;
        return Ok(Some((lock, socket)));
    }
    let sender = UnixDatagram::unbound()?;
    sender.set_nonblocking(true)?;
    sender.send_to(&[u8::from(settings)], &path)
        .context("activating the running browse window")?;
    Ok(None)
}

/// Proof of being this user's one overlay, for as long as it is held.
pub struct Claim {
    /// Where [`send`]'s commands arrive.
    pub listener: UnixListener,
    /// Released by the kernel however the process ends, so a crashed or killed
    /// overlay never blocks the next one.
    _lock: File,
}

/// Why this process can't be the overlay.
#[derive(Debug)]
pub enum ClaimError {
    AlreadyRunning,
    /// The runtime dir can't be used, so nobody can tell whether an overlay is
    /// running or control one.
    Unavailable(anyhow::Error),
}

/// Become this user's overlay. Commands sent from here on wait until
/// [`Claim::listener`] accepts them.
pub fn claim() -> Result<Claim, ClaimError> {
    claim_in(&runtime_dir().map_err(ClaimError::Unavailable)?)
}

fn claim_in(dir: &Path) -> Result<Claim, ClaimError> {
    let unavailable = |e: std::io::Error, path: &Path| {
        ClaimError::Unavailable(anyhow::Error::new(e).context(format!("opening {}", path.display())))
    };
    let lock = try_claim(&dir.join(LOCK)).map_err(ClaimError::Unavailable)?
        .ok_or(ClaimError::AlreadyRunning)?;
    // Holding the lock means any socket file left here is a dead overlay's.
    let socket = dir.join(SOCKET);
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(|e| unavailable(e, &socket))?;
    Ok(Claim { listener, _lock: lock })
}

/// Whether an overlay is up, whoever started it. The overlay sees this as a
/// connection that says nothing.
pub fn overlay_running() -> bool {
    runtime_dir().is_ok_and(|dir| UnixStream::connect(dir.join(SOCKET)).is_ok())
}

/// Send `command` to the running overlay.
pub fn send(command: &Command) -> Result<()> {
    send_in(&runtime_dir()?, command)
}

fn send_in(dir: &Path, command: &Command) -> Result<()> {
    use std::io::Write;

    let path = dir.join(SOCKET);
    match UnixStream::connect(&path) {
        Ok(mut stream) => stream
            .write_all(command.to_string().as_bytes())
            .with_context(|| format!("sending to overlay at {}", path.display())),
        // The common case when settings are edited while the overlay isn't up.
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            anyhow::bail!("no overlay is running (control socket {} absent)", path.display())
        }
        Err(e) => Err(e).with_context(|| format!("connecting to overlay at {}", path.display())),
    }
}

/// The visual/placement fields a running overlay can be reconfigured with at
/// runtime — the subset of [`OverlayConfig`] live-apply covers. The rest
/// (`reward_pitch`, `reward_center_x`) stay restart-only.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveOverlaySettings {
    pub anchor: String,
    pub margin_x: f32,
    pub margin_y: f32,
    pub opacity: f32,
    pub fissures: bool,
    pub fissure_filter: crate::worldstate::FissureFilter,
}

impl From<&OverlayConfig> for LiveOverlaySettings {
    fn from(o: &OverlayConfig) -> Self {
        Self {
            anchor: o.anchor.clone(),
            margin_x: o.margin_x,
            margin_y: o.margin_y,
            opacity: o.opacity,
            fissures: o.fissures,
            fissure_filter: o.fissure_filter.clone(),
        }
    }
}

/// Encode a `HashSet<String>` as a comma-joined, sorted list for a single
/// `apply-settings` token — spaces become underscores (no known mission-type
/// name uses one) so the list survives the wire format's whitespace-based
/// tokenizing untouched.
fn encode_list(items: &std::collections::HashSet<String>) -> String {
    let mut v: Vec<String> = items.iter().map(|s| s.replace(' ', "_")).collect();
    v.sort();
    v.join(",")
}

/// Inverse of [`encode_list`].
fn decode_list(s: &str) -> std::collections::HashSet<String> {
    if s.is_empty() {
        return std::collections::HashSet::new();
    }
    s.split(',').map(|t| t.replace('_', " ")).collect()
}

/// `s` as space-separated `key=value` tokens; the fissure filter's three sets
/// ride along via [`encode_list`].
fn format_settings(s: &LiveOverlaySettings) -> String {
    format!(
        "anchor={} margin_x={} margin_y={} opacity={} fissures={} \
         fissure_tiers={} fissure_types={} fissure_kinds={}",
        s.anchor,
        s.margin_x,
        s.margin_y,
        s.opacity,
        s.fissures,
        encode_list(&s.fissure_filter.tiers),
        encode_list(&s.fissure_filter.mission_types),
        encode_list(&s.fissure_filter.kinds),
    )
}

/// Inverse of [`format_settings`]; `None` if any field is missing or malformed.
fn parse_settings(tokens: &str) -> Option<LiveOverlaySettings> {
    let fields: std::collections::HashMap<&str, &str> =
        tokens.split_whitespace().map(|t| t.split_once('=')).collect::<Option<_>>()?;
    let list = |key| fields.get(key).map(|v| decode_list(v));
    Some(LiveOverlaySettings {
        anchor: fields.get("anchor")?.to_string(),
        margin_x: fields.get("margin_x")?.parse().ok()?,
        margin_y: fields.get("margin_y")?.parse().ok()?,
        opacity: fields.get("opacity")?.parse().ok()?,
        fissures: fields.get("fissures")?.parse().ok()?,
        fissure_filter: crate::worldstate::FissureFilter {
            tiers: list("fissure_tiers")?,
            mission_types: list("fissure_types")?,
            kinds: list("fissure_kinds")?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(fissure_filter: crate::worldstate::FissureFilter) -> LiveOverlaySettings {
        LiveOverlaySettings {
            anchor: "bottom-left".to_string(),
            margin_x: 0.12,
            margin_y: 0.34,
            opacity: 0.75,
            fissures: false,
            fissure_filter,
        }
    }

    #[test]
    fn every_command_survives_the_wire() {
        let filter = crate::worldstate::FissureFilter {
            tiers: ["Axi".to_string(), "Neo".to_string()].into(),
            mission_types: ["Capture".to_string(), "Mobile Defense".to_string()].into(),
            kinds: ["SteelPath".to_string()].into(),
        };
        let commands = WORDS.into_iter().map(|(_, command)| command).chain([
            Command::ApplySettings(settings(filter)),
            Command::ApplySettings(settings(Default::default())),
        ]);
        for command in commands {
            assert_eq!(Command::parse(&command.to_string()), Some(command));
        }
    }

    #[test]
    fn incomplete_or_unknown_lines_are_no_command() {
        for line in ["", "bogus", "apply-settings", "apply-settings anchor=top-right", "apply-settings nonsense"] {
            assert_eq!(Command::parse(line), None, "{line:?}");
        }
    }

    #[test]
    fn live_settings_from_overlay_config() {
        let cfg = OverlayConfig { opacity: 0.5, ..OverlayConfig::default() };
        let live = LiveOverlaySettings::from(&cfg);
        assert_eq!(live.anchor, cfg.anchor);
        assert_eq!(live.opacity, 0.5);
    }

    #[test]
    fn concurrent_launches_share_one_window_and_leave_the_tray_and_overlay_independent() {
        let _guard = crate::PROCESS_LOCK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("wf-launch-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let tray = try_claim(&dir.join(TRAY_LOCK)).unwrap().unwrap();
        assert!(try_claim(&dir.join(TRAY_LOCK)).unwrap().is_none());
        let _overlay = claim_in(&dir).unwrap();
        let barrier = std::sync::Barrier::new(4);
        let mut windows = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..4).map(|_| scope.spawn(|| {
                barrier.wait();
                browser_in(&dir, true).unwrap()
            })).collect();
            starts.into_iter().filter_map(|t| t.join().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(windows.len(), 1);
        let (guard, socket) = windows.pop().unwrap();
        assert!(browser_in(&dir, false).unwrap().is_none());
        for expected in [1, 1, 1, 0] {
            let mut buf = [0; 2];
            assert_eq!(socket.recv(&mut buf).unwrap(), 1);
            assert_eq!(buf[0], expected);
        }
        drop((guard, socket, tray));
        assert!(browser_in(&dir, false).unwrap().is_some());
        assert!(try_claim(&dir.join(TRAY_LOCK)).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_overlay_is_refused_until_the_first_is_gone() {
        let _guard = crate::PROCESS_LOCK_TEST.lock().unwrap_or_else(|e| e.into_inner());
        use std::io::Read;

        let dir = std::env::temp_dir().join(format!("wf-claim-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(send_in(&dir, &Command::Toggle).is_err());

        let first = claim_in(&dir).unwrap();
        assert!(matches!(claim_in(&dir), Err(ClaimError::AlreadyRunning)));
        // The refused one must not have taken the socket away.
        send_in(&dir, &Command::Toggle).unwrap();
        let mut line = String::new();
        first.listener.accept().unwrap().0.read_to_string(&mut line).unwrap();
        assert_eq!(Command::parse(&line), Some(Command::Toggle));

        // Its socket file stays behind, as after a crash.
        drop(first);
        assert!(claim_in(&dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

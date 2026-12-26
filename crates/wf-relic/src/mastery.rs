//! Mastery tracking via Digital Extremes' **public** profile API.
//!
//! `getProfileViewingData.php?playerId=<accountId>` returns public profile data
//! (the same the game shows when you inspect a player) — no authentication. Its
//! `LoadOutInventory.XPInfo` lists every item the player has earned affinity on,
//! by internal path and lifetime affinity. An item is **mastered** once its
//! lifetime affinity reaches the rank-30 cap (which never resets, even on Forma),
//! so `affinity >= cap` is a stable mastery test.
//!
//! Caps derive from the standard formula (cumulative affinity to rank 30):
//! weapons `1000·r²/2 = 450,000`; Warframes/companions/archwing `2×` that
//! `= 900,000`. Verified against a real high-MR profile.
//!
//! This is DE's own endpoint and the only source. A copy proxied by
//! `warframestat.us` used to be tried first, but it can't outlast an outage of
//! DE's, and it got to see every player's account id. When DE doesn't answer,
//! [`load`] keeps using the last profile it got.
//!
//! Requests send [`wf_data::DE_USER_AGENT`]; see there for why.

use std::collections::HashSet;

use anyhow::Context;
use serde::Deserialize;

use crate::part_quantities::PartQuantities;
use crate::prime_part::built_name;

/// Profile endpoint (public, no auth).
const ENDPOINT: &str = "https://api.warframe.com/cdn/getProfileViewingData.php";

const WEAPON_CAP: u64 = 450_000;
const FRAME_CAP: u64 = 900_000;

/// Which items a player has mastered.
///
/// Mastery is matched by exact internal path — what the profile reports, and
/// what WFCD lists as each Prime's `uniqueName`. Display names can't be derived
/// from paths (Hildryn is `IronFrame`, Euphona Prime is `AllNew1hSG`), and
/// comparing them loosely mistakes one item for another (Bo for Boltor).
///
/// It can also be [`unknown`](Self::unknown): no account id, or no profile to
/// read. That is not the same as having mastered nothing, so there is no
/// `Default`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterySet {
    /// Why nothing is known, if nothing is.
    unknown_because: Option<String>,
    paths: HashSet<String>,
    primes: HashSet<String>,
}

impl MasterySet {
    /// How many Primes are mastered.
    pub fn len(&self) -> usize {
        self.primes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.primes.is_empty()
    }

    /// Nothing is known about what the player has mastered, for this reason.
    pub fn unknown(because: impl Into<String>) -> Self {
        Self { unknown_because: Some(because.into()), paths: HashSet::new(), primes: HashSet::new() }
    }

    pub fn is_known(&self) -> bool {
        self.unknown_because.is_none()
    }

    /// Why mastery is unknown; `None` when it's known.
    pub fn unknown_because(&self) -> Option<&str> {
        self.unknown_because.as_deref()
    }

    /// `"12 mastered"`, or that it isn't known.
    pub fn summary(&self) -> String {
        if self.is_known() {
            format!("{} mastered", self.len())
        } else {
            "mastery unknown".to_string()
        }
    }

    /// The set for a profile's mastered item paths, with Primes named by
    /// `catalogue`.
    fn new(paths: Vec<String>, catalogue: &PartQuantities) -> Self {
        let primes = paths.iter().filter_map(|p| catalogue.prime_at(p)).map(str::to_string).collect();
        Self { unknown_because: None, paths: paths.into_iter().collect(), primes }
    }

    /// Build a set from a profile's `(item_path, lifetime_affinity)` pairs.
    pub fn from_xp(entries: impl IntoIterator<Item = (String, u64)>, catalogue: &PartQuantities) -> Self {
        Self::new(mastered_paths(entries), catalogue)
    }

    /// A set in which exactly these Primes are mastered, for tests.
    pub fn of_primes_for_test(primes: &[&str]) -> Self {
        Self { unknown_because: None, paths: HashSet::new(), primes: primes.iter().map(|p| p.to_string()).collect() }
    }

    /// Whether the Prime that `name` — its own name, or a reward that builds
    /// it — refers to has been mastered; `None` when mastery is unknown.
    pub fn status(&self, name: &str) -> Option<bool> {
        self.is_known().then(|| self.is_mastered(name))
    }

    /// Whether `name` (see [`Self::status`]) is known to be mastered. Anything
    /// shown to the player as *un*mastered should ask [`Self::status`].
    pub fn is_mastered(&self, name: &str) -> bool {
        self.primes.contains(&built_name(name))
    }

    /// Whether the item at internal path `item_type`, as the inventory and
    /// profile both name it, has been mastered.
    pub fn is_mastered_by_path(&self, item_type: &str) -> bool {
        self.paths.contains(item_type)
    }
}

/// The paths whose lifetime affinity has reached their rank-30 cap.
fn mastered_paths(entries: impl IntoIterator<Item = (String, u64)>) -> Vec<String> {
    entries.into_iter().filter(|(path, xp)| *xp >= cap_for(path)).map(|(path, _)| path).collect()
}

/// Fetch the mastered set of `account_id`, bypassing the cache.
pub async fn fetch(
    client: &reqwest::Client,
    account_id: &str,
    catalogue: &PartQuantities,
) -> anyhow::Result<MasterySet> {
    Ok(MasterySet::new(fetch_paths(client, account_id).await?, catalogue))
}

/// Fetch the mastered item paths of `account_id` (24-hex).
async fn fetch_paths(client: &reqwest::Client, account_id: &str) -> anyhow::Result<Vec<String>> {
    let profile = fetch_profile(client, account_id).await?.context("profile response had no Results")?;
    let paths = mastered_paths(profile.loadout.xp_info.into_iter().map(|e| (e.item_type, e.xp)));
    tracing::info!("mastery: {} mastered items for {account_id}", paths.len());
    Ok(paths)
}

/// Fetch just the public `DisplayName` for `account_id`, used to verify that a
/// candidate account id (e.g. scraped from `EE.log`) actually belongs to the
/// local player. Returns `None` if the profile has no name / does not exist.
pub async fn fetch_display_name(
    client: &reqwest::Client,
    account_id: &str,
) -> anyhow::Result<Option<String>> {
    let profile = fetch_profile(client, account_id).await?;
    Ok(profile.map(|p| p.display_name).filter(|n| !n.is_empty()))
}

/// Fetch the public profile of `account_id`; `None` if there is none.
async fn fetch_profile(client: &reqwest::Client, account_id: &str) -> anyhow::Result<Option<ProfileResult>> {
    tracing::debug!("GET {ENDPOINT}?playerId={account_id}");
    let response = client
        .get(format!("{ENDPOINT}?playerId={account_id}"))
        .header("User-Agent", wf_data::DE_USER_AGENT)
        .send()
        .await?
        .error_for_status()
        .context("profile request failed (is the account id correct?)")?
        .json::<ProfileResponse>()
        .await
        .context("parsing profile JSON")?;
    Ok(response.results.into_iter().next())
}

/// Base cooldown before retrying a failed profile fetch, doubling per
/// consecutive failure via [`wf_data::poll::backoff_interval`] (the same
/// helper `eaef86e` gave the worldstate/riven-price polling loops) and
/// capped at [`MASTERY_RETRY_CAP`].
const MASTERY_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// Ceiling on [`MASTERY_RETRY_BASE`]'s backoff — long enough to stop
/// hammering a blocked/down endpoint, short enough to notice it come back
/// within a session.
const MASTERY_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

/// Mastery data is refreshed at most this often (it changes slowly).
const MASTERY_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// The mastery of `account_id`'s player, and where it came from. With no
/// account, or nothing to read, the set is [`MasterySet::unknown`] and says why.
pub async fn load(
    client: &reqwest::Client,
    account_id: Option<&str>,
    catalogue: &PartQuantities,
) -> (MasterySet, Option<wf_data::cache::Origin>) {
    let Some(account_id) = account_id else {
        return (MasterySet::unknown("no account id is set"), None);
    };
    match load_cached(client, account_id, catalogue).await {
        Ok((set, origin)) => (set, Some(origin)),
        Err(e) => (MasterySet::unknown(format!("{e:#}")), None),
    }
}

/// Follow account changes after the initial load. Recheck the daily cache
/// independently of world state, cancelling obsolete lookups on a switch.
pub async fn follow(
    client: &reqwest::Client,
    catalogue: &PartQuantities,
    mut account: tokio::sync::watch::Receiver<Option<String>>,
    mut publish: impl FnMut(Option<String>, MasterySet),
) {
    let mut immediate = false;
    loop {
        let id = account.borrow().clone();
        tokio::select! {
            biased;
            changed = account.changed() => {
                if changed.is_err() {
                    return;
                }
                let next = account.borrow_and_update().clone();
                immediate = next.is_some();
                let why = if immediate { "loading mastery" } else { "no account id is set" };
                publish(next, MasterySet::unknown(why));
            }
            (set, _) = async {
                if !immediate {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                }
                load(client, id.as_deref(), catalogue).await
            }, if id.is_some() => {
                if matches!(account.has_changed(), Ok(false)) {
                    publish(id, set);
                }
                immediate = false;
            }
        }
    }
}

/// Load the mastered set from a disk cache when fresh (younger than
/// [`MASTERY_TTL`]), otherwise refetch, falling back to a stale cache on network
/// failure. A failed fetch also persists a retry-backoff marker (see
/// [`retry_cooldown_remaining`]) to disk, so a *process restart* within the
/// cooldown window skips the network call instead of re-attempting it: this
/// function is called fresh on every CLI subcommand invocation and every
/// tray relaunch, so without persisting the backoff to disk, a user
/// restarting every few minutes during a DE-side outage would silently
/// re-hit a blocked endpoint every single time. The cooldown counts as a
/// stale-cache fallback (no request is sent while it runs).
///
/// An error means mastery is unknown: there is neither a cache nor a profile
/// to read, or no `catalogue` to tie its paths to Primes.
async fn load_cached(
    client: &reqwest::Client,
    account_id: &str,
    catalogue: &PartQuantities,
) -> anyhow::Result<(MasterySet, wf_data::cache::Origin)> {
    anyhow::ensure!(!catalogue.is_empty(), "the Prime catalogue is unavailable");
    // `-v6`: holds raw item paths, not name-like keys derived from them.
    let file = format!("mastery-v6-{account_id}.json");
    let cached = wf_data::cache::load_blob::<Vec<String>>(&file);
    if let Some(cached) = &cached {
        if cached.age() < MASTERY_TTL {
            tracing::debug!("mastery from cache ({} items)", cached.value.len());
            let origin = wf_data::cache::Origin::Cache { age: cached.age() };
            return Ok((MasterySet::new(cached.value.clone(), catalogue), origin));
        }
    }
    let stale = |cached: Option<wf_data::cache::Stamped<Vec<String>>>, error: String| match cached {
        Some(c) => {
            let origin = wf_data::cache::Origin::StaleCache { age: c.age(), error };
            Ok((MasterySet::new(c.value, catalogue), origin))
        }
        None => Err(anyhow::anyhow!(error)),
    };

    if let Some(wait) = retry_cooldown_remaining(account_id) {
        tracing::debug!("mastery refresh skipped (retrying in {wait:?})");
        let mins = wait.as_secs().div_ceil(60);
        return stale(cached, format!("last profile download failed; next retry in {mins} min"));
    }

    match fetch_paths(client, account_id).await {
        Ok(paths) => {
            let _ = wf_data::cache::save_blob(&file, &paths);
            clear_retry_state(account_id);
            Ok((MasterySet::new(paths, catalogue), wf_data::cache::Origin::Downloaded))
        }
        Err(e) => {
            let failures = record_retry_failure(account_id);
            tracing::warn!("mastery refresh failed (failure #{failures}): {e:#}");
            stale(cached, format!("{e:#}"))
        }
    }
}

/// `<cache_dir>/mastery-fail-<account_id>.json`'s name: a persisted
/// consecutive-failure counter for `account_id`'s profile fetch, stamped
/// with when it was last written (via [`wf_data::cache::save_blob`]'s
/// [`wf_data::cache::Stamped`] wrapper) — that timestamp doubles as "when did the
/// most recent failure happen," which is all [`retry_cooldown_remaining`]
/// needs.
fn retry_file(account_id: &str) -> String {
    format!("mastery-fail-{account_id}.json")
}

/// How much longer to wait before retrying a failed profile fetch, if a
/// previous failure's backoff cooldown hasn't elapsed yet. `None` means
/// either there's no recorded failure, or its cooldown has already passed —
/// either way, safe to attempt a fetch now.
fn retry_cooldown_remaining(account_id: &str) -> Option<std::time::Duration> {
    let stamped = wf_data::cache::load_blob::<u32>(&retry_file(account_id))?;
    // `failures - 1` so the *first* failure gets `MASTERY_RETRY_BASE`
    // (not `2×`) — `backoff_interval` treats `0` as "no failures yet."
    let cooldown = wf_data::poll::backoff_interval(
        MASTERY_RETRY_BASE,
        stamped.value.saturating_sub(1),
        MASTERY_RETRY_CAP,
    );
    let elapsed = stamped.age();
    (elapsed < cooldown).then(|| cooldown - elapsed)
}

/// Bump and persist `account_id`'s consecutive-failure count, returning the
/// new count.
fn record_retry_failure(account_id: &str) -> u32 {
    let file = retry_file(account_id);
    let failures = wf_data::cache::load_blob::<u32>(&file).map(|s| s.value).unwrap_or(0) + 1;
    let _ = wf_data::cache::save_blob(&file, &failures);
    failures
}

/// Clear `account_id`'s retry-backoff state after a successful fetch, so the
/// next failure (whenever it happens) starts its backoff from scratch
/// instead of picking up where a since-resolved outage left off.
fn clear_retry_state(account_id: &str) {
    if let Ok(dir) = wf_data::cache::cache_dir() {
        let _ = std::fs::remove_file(dir.join(retry_file(account_id)));
    }
}

#[derive(Deserialize)]
struct ProfileResponse {
    #[serde(rename = "Results", default)]
    results: Vec<ProfileResult>,
}

#[derive(Deserialize)]
struct ProfileResult {
    #[serde(rename = "LoadOutInventory", default)]
    loadout: LoadOut,
    #[serde(rename = "DisplayName", default)]
    display_name: String,
}

#[derive(Deserialize, Default)]
struct LoadOut {
    #[serde(rename = "XPInfo", default)]
    xp_info: Vec<XpEntry>,
}

#[derive(Deserialize)]
struct XpEntry {
    #[serde(rename = "ItemType")]
    item_type: String,
    #[serde(rename = "XP", default)]
    xp: u64,
}

/// Rank-30 affinity cap for an item, chosen by its category path. Sentinel
/// **bodies** get the frame cap (`/SentinelPowersuits/`, e.g.
/// `.../Sentinels/SentinelPowersuits/PrimeWyrmPowerSuit`) same as a Warframe;
/// sentinel **weapons** (`.../Sentinels/SentinelWeapons/PrimeLaserRifle`) are
/// still weapons and must fall through to the weapon cap — matching on the
/// broader `/sentinels/` parent segment used to catch both and wrongly gave
/// every sentinel weapon a 900k cap instead of 450k, live-verified as a real
/// false "not mastered" for a weapon already at 453,843 XP (issue #65).
fn cap_for(path: &str) -> u64 {
    let p = path.to_ascii_lowercase();
    if p.contains("/powersuits/")
        || p.contains("/sentinelpowersuits/")
        || p.contains("kubrow")
        || p.contains("catbrow")
        || p.contains("necromech")
    {
        FRAME_CAP
    } else {
        WEAPON_CAP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_by_category() {
        assert_eq!(cap_for("/Lotus/Powersuits/Ember/EmberPrime"), FRAME_CAP);
        assert_eq!(cap_for("/Lotus/Weapons/Tenno/LongGuns/BratonPrime"), WEAPON_CAP);
    }

    #[test]
    fn caps_a_sentinel_body_at_the_frame_cap_but_its_weapon_at_the_weapon_cap() {
        // Both nest under the same `/Sentinels/` parent — only the powersuit
        // (the pet body) gets the frame cap; its weapon is still a weapon.
        assert_eq!(
            cap_for("/Lotus/Types/Sentinels/SentinelPowersuits/PrimeWyrmPowerSuit"),
            FRAME_CAP
        );
        assert_eq!(
            cap_for("/Lotus/Types/Sentinels/SentinelWeapons/PrimeLaserRifle"),
            WEAPON_CAP
        );
    }

    fn catalogue() -> PartQuantities {
        PartQuantities::from_paths_for_test(vec![
            ("/Lotus/Powersuits/IronFrame/IronFramePrime", "Hildryn Prime"),
            ("/Lotus/Weapons/Tenno/Pistols/AllNew1hSG/AllNew1hSG", "Euphona Prime"),
            ("/Lotus/Weapons/Tenno/Melee/Staff/PrimeBo/PrimeBoWeapon", "Bo Prime"),
            ("/Lotus/Weapons/Tenno/LongGuns/PrimeBoltor/PrimeBoltor", "Boltor Prime"),
            ("/Lotus/Types/Sentinels/SentinelWeapons/PrimeLaserRifle", "Prime Laser Rifle Prime"),
            ("/Lotus/Weapons/Tenno/Bows/PrimeCernos/PrimeCernos", "Cernos Prime"),
        ])
    }

    fn mastered(path: &str, xp: u64) -> MasterySet {
        MasterySet::from_xp([(path.to_string(), xp)], &catalogue())
    }

    #[test]
    fn a_prime_is_mastered_by_its_path_whatever_that_path_is_called() {
        let set = mastered("/Lotus/Powersuits/IronFrame/IronFramePrime", 900_000);
        assert!(set.is_mastered("Hildryn Prime"));
        assert!(set.is_mastered("Hildryn Prime Neuroptics Blueprint"));
        assert!(set.is_mastered_by_path("/Lotus/Powersuits/IronFrame/IronFramePrime"));
        // Its path doesn't say "Prime" at all.
        assert!(mastered("/Lotus/Weapons/Tenno/Pistols/AllNew1hSG/AllNew1hSG", 450_000)
            .is_mastered("Euphona Prime Barrel"));
    }

    #[test]
    fn mastering_one_item_never_masters_another_with_a_similar_name() {
        let boltor = mastered("/Lotus/Weapons/Tenno/LongGuns/PrimeBoltor/PrimeBoltor", 450_000);
        assert!(boltor.is_mastered("Boltor Prime Barrel"));
        assert!(!boltor.is_mastered("Bo Prime Handle"));
        // A vanilla item isn't its Prime, nor is another variant.
        for path in ["/Lotus/Weapons/Tenno/LongGuns/Boltor/Boltor", "/Lotus/Weapons/PrimeCernos/DerelictCernos"] {
            assert_eq!(mastered(path, 900_000).len(), 0, "{path}");
        }
    }

    #[test]
    fn unknown_mastery_is_not_nothing_mastered() {
        assert_eq!(MasterySet::unknown("").status("Bo Prime"), None);
        assert_eq!(MasterySet::of_primes_for_test(&[]).status("Bo Prime"), Some(false));
        assert_eq!(MasterySet::of_primes_for_test(&["Bo Prime"]).status("Bo Prime Handle"), Some(true));
    }

    #[tokio::test]
    async fn changing_account_invalidates_mastery_before_loading_and_clearing_disables_it() {
        let (tx, rx) = tokio::sync::watch::channel(Some("old".to_string()));
        let client = wf_data::http_client();
        let quantities = PartQuantities::empty();
        let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
        let profiles = follow(&client, &quantities, rx, |id, set| {
            send.send((id, set.unknown_because().unwrap().to_string())).unwrap();
        });
        let check = async {
            tx.send(Some("new".into())).unwrap();
            let (id, reason) = events.recv().await.unwrap();
            assert_eq!(id.as_deref(), Some("new"));
            assert_eq!(reason, "loading mastery");
            let (id, reason) = events.recv().await.unwrap();
            assert_eq!(id.as_deref(), Some("new"));
            assert!(reason.contains("catalogue"));
            tx.send(None).unwrap();
            let (id, reason) = events.recv().await.unwrap();
            assert!(id.is_none());
            assert_eq!(reason, "no account id is set");
        };
        tokio::select! {
            _ = profiles => panic!("profile refresh stopped"),
            result = tokio::time::timeout(std::time::Duration::from_secs(2), check) => result.unwrap(),
        }
    }

    #[tokio::test]
    async fn mastery_that_cannot_be_read_is_unknown_and_says_why() {
        // Within the cooldown of a failed fetch, so no request is made.
        let id = test_account_id("unreadable");
        record_retry_failure(&id);
        let client = reqwest::Client::new();
        let (set, origin) = load(&client, Some(&id), &catalogue()).await;
        cleanup_retry_state(&id);
        assert!(set.unknown_because().unwrap().contains("next retry"));
        assert!(origin.is_none());
        assert_eq!(set.summary(), "mastery unknown");

        for (account, catalogue, why) in
            [(None, catalogue(), "no account id"), (Some("x"), PartQuantities::empty(), "catalogue is unavailable")]
        {
            let (set, _) = load(&client, account, &catalogue).await;
            assert!(set.unknown_because().unwrap().contains(why));
        }
    }

    #[test]
    fn an_item_below_its_cap_is_not_mastered() {
        let path = "/Lotus/Weapons/Tenno/LongGuns/PrimeBoltor/PrimeBoltor";
        assert!(!mastered(path, 100_000).is_mastered_by_path(path));
        // A sentinel weapon has the weapon cap, not its body's (issue #65).
        let path = "/Lotus/Types/Sentinels/SentinelWeapons/PrimeLaserRifle";
        assert!(mastered(path, 453_843).is_mastered_by_path(path));
    }

    /// Unique per test (and cleaned up after) since these tests hit the real
    /// on-disk cache dir, same isolation approach as `wf_data::cache`'s own tests.
    fn test_account_id(case: &str) -> String {
        format!("test-{}-{case}", std::process::id())
    }

    fn cleanup_retry_state(account_id: &str) {
        clear_retry_state(account_id);
    }

    #[test]
    fn retry_cooldown_is_none_with_no_recorded_failure() {
        let id = test_account_id("no-failure");
        assert!(retry_cooldown_remaining(&id).is_none());
    }

    #[test]
    fn a_recorded_failure_starts_a_cooldown_of_roughly_the_base_interval() {
        let id = test_account_id("one-failure");
        assert_eq!(record_retry_failure(&id), 1);
        let wait = retry_cooldown_remaining(&id).expect("cooldown active right after a failure");
        // Freshly recorded, so almost the full base interval should remain.
        assert!(wait > MASTERY_RETRY_BASE - std::time::Duration::from_secs(2));
        assert!(wait <= MASTERY_RETRY_BASE);
        cleanup_retry_state(&id);
    }

    #[test]
    fn consecutive_failures_double_the_cooldown() {
        let id = test_account_id("two-failures");
        record_retry_failure(&id);
        assert_eq!(record_retry_failure(&id), 2);
        let wait = retry_cooldown_remaining(&id).expect("cooldown active after a second failure");
        assert!(wait > MASTERY_RETRY_BASE);
        assert!(wait <= MASTERY_RETRY_BASE * 2);
        cleanup_retry_state(&id);
    }

    #[test]
    fn clearing_retry_state_lifts_the_cooldown() {
        let id = test_account_id("cleared");
        record_retry_failure(&id);
        assert!(retry_cooldown_remaining(&id).is_some());
        clear_retry_state(&id);
        assert!(retry_cooldown_remaining(&id).is_none());
    }
}

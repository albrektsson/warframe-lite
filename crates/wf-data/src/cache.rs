//! Small disk-backed caches under `~/.cache/warframe-lite/`.
//!
//! Two shapes:
//! * [`Store`] — a directory of single timestamped values, with atomic writes
//!   and locked read-modify-write; [`save_blob`] / [`load_blob`] are its
//!   shorthand for the app's own directory.
//! * [`KeyedCache`] — a persisted `key → timestamped value` map (per-item
//!   prices), designed to serve **stale data instantly** when the network is
//!   slow, which is what the few-second relic-selection window needs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Seconds since the Unix epoch.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `~/.cache/warframe-lite/`, created if missing.
pub fn cache_dir() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "warframe-lite")
        .context("could not determine a cache directory")?;
    let dir = dirs.cache_dir().to_path_buf();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// A value tagged with when it was fetched.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stamped<V> {
    pub value: V,
    pub fetched_at: u64,
}

impl<V> Stamped<V> {
    /// How long ago this value was fetched.
    pub fn age(&self) -> Duration {
        Duration::from_secs(now_unix().saturating_sub(self.fetched_at))
    }
}

/// Format a [`Duration`] (typically from [`Stamped::age`]) as a short "N unit
/// ago" string for cache-freshness display, e.g. `"5m ago"`, `"2h ago"`.
pub fn format_age(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86400 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86400)
    }
}

/// Serializable wrapper borrowing its value, used only for writing.
#[derive(Serialize)]
struct StampedRef<'a, V> {
    value: &'a V,
    fetched_at: u64,
}

/// Write `bytes` to `path` so that a concurrent reader only ever sees the old
/// complete file or the new complete one: a sibling temp file is written first
/// and renamed over `path` (atomic within one filesystem). A plain
/// `std::fs::write` truncates in place, and a reader landing in that gap sees
/// a corrupt file — which [`Store::update`] would then treat as a foreign
/// format and move aside. Same approach as `crate::config::Config::save`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().context("cache path has no parent directory")?;
    let file_name = path.file_name().context("cache path has no file name")?.to_string_lossy();
    // The counter keeps two threads of one process off the same temp file.
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replacing {}", path.display()));
    }
    Ok(())
}

/// Hold an exclusive lock on `path`'s sibling `.lock` file for the guard's
/// lifetime, serializing read-modify-write cycles across processes (overlay,
/// browse window, `mem-scan`) and threads. Best-effort: on a filesystem
/// without lock support the caller proceeds unlocked, as before.
fn lock_for_update(path: &Path) -> Option<std::fs::File> {
    let name = path.file_name()?.to_string_lossy();
    let lock_path = path.with_file_name(format!(".{name}.lock"));
    let file = std::fs::File::create(&lock_path).ok()?;
    match file.lock() {
        Ok(()) => Some(file),
        Err(e) => {
            tracing::debug!("could not lock {}: {e}", lock_path.display());
            None
        }
    }
}

/// A directory of timestamped values, one JSON file per name. Writes are
/// atomic and [`Self::update`] is serialized across processes, so callers
/// never need to think about who else writes the same file.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// The app's own [`cache_dir`].
    pub fn open() -> Result<Self> {
        Ok(Self { dir: cache_dir()? })
    }

    /// A store rooted at `dir`, which must exist — for tests.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Detect atomic replacements even if two writes have the same timestamp.
    pub fn revision(&self, name: &str) -> Option<(SystemTime, u64)> {
        use std::os::unix::fs::MetadataExt;

        let meta = std::fs::metadata(self.dir.join(name)).ok()?;
        Some((meta.modified().ok()?, meta.ino()))
    }

    /// Persist `value` under `name` with the current timestamp.
    pub fn save<V: Serialize>(&self, name: &str, value: &V) -> Result<()> {
        let wrapped = StampedRef { value, fetched_at: now_unix() };
        let bytes = serde_json::to_vec(&wrapped).context("serializing cache blob")?;
        write_atomic(&self.dir.join(name), &bytes)
    }

    /// The value under `name`, if present and valid.
    pub fn load<V: DeserializeOwned>(&self, name: &str) -> Option<Stamped<V>> {
        let bytes = std::fs::read(self.dir.join(name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Read-modify-write `name` under an inter-process lock: `f` changes
    /// whatever is on disk *now*, and the result is saved only if `f` returns
    /// `true`. Returns whether a save happened.
    ///
    /// An absent file starts from `V::default()`. So does one in a format we
    /// can no longer parse, after moving it to a `.bak` rather than discarding
    /// it (ADR-0005's "back up and start clean"). A file that exists but can't
    /// be *read* is an error: it may be perfectly good.
    pub fn update<V: Serialize + DeserializeOwned + Default>(
        &self,
        name: &str,
        f: impl FnOnce(&mut V) -> bool,
    ) -> Result<bool> {
        let path = self.dir.join(name);
        let _lock = lock_for_update(&path);
        let mut value: V = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Stamped<V>>(&bytes) {
                Ok(s) => s.value,
                Err(_) => {
                    back_up(&path)?;
                    V::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => V::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        if !f(&mut value) {
            return Ok(false);
        }
        self.save(name, &value)?;
        Ok(true)
    }

    /// Move `name` aside to its `.bak`, leaving it absent. A no-op if it
    /// already is.
    pub fn reset(&self, name: &str) -> Result<()> {
        let path = self.dir.join(name);
        let _lock = lock_for_update(&path);
        if path.exists() {
            back_up(&path)?;
        }
        Ok(())
    }
}

fn back_up(path: &Path) -> Result<()> {
    let bak = path.with_extension("json.bak");
    std::fs::rename(path, &bak).with_context(|| format!("backing up {}", path.display()))?;
    tracing::info!("backed up {} to {}", path.display(), bak.display());
    Ok(())
}

/// [`Store::save`] in the app's own [`cache_dir`].
pub fn save_blob<V: Serialize>(name: &str, value: &V) -> Result<()> {
    Store::open()?.save(name, value)
}

/// [`Store::load`] from the app's own [`cache_dir`].
pub fn load_blob<V: DeserializeOwned>(name: &str) -> Option<Stamped<V>> {
    Store::open().ok()?.load(name)
}

/// Where a [`load_or_fetch`] value actually came from — so a UI can tell the
/// player whether a step read a local file or went out to the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A cached copy younger than the caller's TTL; no network request made.
    Cache { age: Duration },
    /// Freshly downloaded (no cache, or the cache was past its TTL).
    Downloaded,
    /// The cache was past its TTL, the refresh download failed, and the old
    /// copy was used anyway.
    StaleCache { age: Duration, error: String },
}

impl Origin {
    /// Short human-readable form, e.g. `"from cache (2h old)"`.
    pub fn describe(&self) -> String {
        match self {
            Origin::Cache { age } => format!("from cache ({} old)", format_age(*age).trim_end_matches(" ago")),
            Origin::Downloaded => "downloaded".to_string(),
            Origin::StaleCache { age, error } => format!(
                "download failed ({error}) — using cache ({} old)",
                format_age(*age).trim_end_matches(" ago")
            ),
        }
    }
}

/// The "fresh cache, else download, else stale cache" load every catalogue in
/// this app uses, reporting which path it took ([`Origin`]):
///
/// - `<cache_dir>/<name>` younger than `ttl` → returned as-is, no fetch;
/// - otherwise `fetch()` runs; on success the result is saved and returned;
/// - on failure, a stale cached copy is returned if there is one, else the
///   fetch error.
pub async fn load_or_fetch<V, Fut>(
    name: &str,
    ttl: Duration,
    fetch: impl FnOnce() -> Fut,
) -> Result<(V, Origin)>
where
    V: Serialize + DeserializeOwned,
    Fut: std::future::Future<Output = Result<V>>,
{
    let cached = load_blob::<V>(name);
    if let Some(c) = &cached {
        if c.age() < ttl {
            let age = c.age();
            return Ok((cached.unwrap().value, Origin::Cache { age }));
        }
    }
    match fetch().await {
        Ok(v) => {
            let _ = save_blob(name, &v);
            Ok((v, Origin::Downloaded))
        }
        Err(e) => match cached {
            Some(c) => {
                tracing::warn!("{name} refresh failed ({e:#}); using stale cache");
                let age = c.age();
                Ok((c.value, Origin::StaleCache { age, error: format!("{e:#}") }))
            }
            None => Err(e),
        },
    }
}

/// A persisted `key → timestamped value` map.
pub struct KeyedCache<V> {
    path: PathBuf,
    map: Mutex<HashMap<String, Stamped<V>>>,
    revision: Mutex<Option<(SystemTime, u64)>>,
}

impl<V: Serialize + DeserializeOwned + Clone> KeyedCache<V> {
    /// Load a keyed cache from `<cache_dir>/<file_name>` (empty if absent).
    pub fn load(file_name: &str) -> Self {
        let path = cache_dir()
            .map(|d| d.join(file_name))
            .unwrap_or_else(|_| PathBuf::from(file_name));
        let revision = Self::identity(&path);
        let map = Self::read(&path);
        tracing::debug!("loaded {} cached entries from {}", map.len(), path.display());
        Self {
            path,
            map: Mutex::new(map),
            revision: Mutex::new(revision),
        }
    }

    fn identity(path: &Path) -> Option<(SystemTime, u64)> {
        use std::os::unix::fs::MetadataExt;
        let meta = path.metadata().ok()?;
        Some((meta.modified().ok()?, meta.ino()))
    }

    /// Merge prices published by another client since this snapshot.
    pub fn refresh(&self) {
        let mut revision = self.revision.lock().unwrap();
        let current = Self::identity(&self.path);
        if current != *revision {
            self.merge(&mut self.map.lock().unwrap());
            *revision = current;
        }
    }

    /// Get a stamped value by key (cloned).
    pub fn get(&self, key: &str) -> Option<Stamped<V>> {
        self.map.lock().unwrap().get(key).cloned()
    }

    /// Insert/replace a value with the current timestamp (in memory only —
    /// call [`save`](Self::save) to persist).
    pub fn put(&self, key: &str, value: V) {
        self.map.lock().unwrap().insert(
            key.to_string(),
            Stamped {
                value,
                fetched_at: now_unix(),
            },
        );
    }

    fn read(path: &Path) -> HashMap<String, Stamped<V>> {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Persist to disk (best-effort; logs on failure), merging with what other
    /// processes saved since this cache was loaded: the newer value of each key
    /// wins, here and on disk.
    pub fn save(&self) {
        if let Err(e) = self.try_save() {
            tracing::warn!("failed to persist cache {}: {e:#}", self.path.display());
        }
    }

    fn try_save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let _lock = lock_for_update(&self.path);
        let mut revision = self.revision.lock().unwrap();
        let mut map = self.map.lock().unwrap();
        if *revision != Self::identity(&self.path) {
            self.merge(&mut map);
        }
        let bytes = serde_json::to_vec(&*map).context("serializing keyed cache")?;
        write_atomic(&self.path, &bytes)?;
        *revision = Self::identity(&self.path);
        Ok(())
    }

    fn merge(&self, map: &mut HashMap<String, Stamped<V>>) {
        for (key, theirs) in Self::read(&self.path) {
            match map.get(&key) {
                Some(ours) if ours.fetched_at >= theirs.fetched_at => {}
                _ => {
                    map.insert(key, theirs);
                }
            }
        }
    }

    /// Number of cached entries.
    pub fn len(&self) -> usize {
        self.map.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyed_cache_roundtrips_via_disk() {
        let name = format!("wf-cache-test-{}.json", std::process::id());
        let c = KeyedCache::<u32>::load(&name);
        c.put("a", 10);
        c.put("b", 20);
        c.save();

        let c2 = KeyedCache::<u32>::load(&name);
        assert_eq!(c2.get("a").map(|s| s.value), Some(10));
        assert_eq!(c2.get("b").map(|s| s.value), Some(20));
        assert!(c2.get("missing").is_none());

        // cleanup
        if let Ok(dir) = cache_dir() {
            let _ = std::fs::remove_file(dir.join(&name));
            let _ = std::fs::remove_file(dir.join(format!(".{name}.lock")));
        }
    }

    #[test]
    fn saving_a_keyed_cache_keeps_what_another_process_saved_meanwhile() {
        let scratch = Scratch::new("merge");
        let open = || KeyedCache::<u32> { path: scratch.0.join("prices.json"), map: Mutex::default(), revision: Mutex::default() };
        let put_at = |c: &KeyedCache<u32>, key: &str, value, fetched_at| {
            c.map.lock().unwrap().insert(key.to_string(), Stamped { value, fetched_at });
        };
        let (overlay, browse) = (open(), open());
        put_at(&overlay, "shared", 1, 100);
        put_at(&overlay, "overlay", 2, 100);
        put_at(&browse, "shared", 3, 200);
        browse.save();
        overlay.save();

        let on_disk = KeyedCache::<u32>::read(&overlay.path);
        assert_eq!(on_disk["shared"].value, 3, "the newer price survives");
        assert_eq!(on_disk["overlay"].value, 2);
        assert_eq!(overlay.get("shared").unwrap().value, 3);
    }

    /// An empty scratch directory, removed on drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("wf-cache-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    type Counts = HashMap<String, u32>;

    #[test]
    fn update_builds_on_what_another_writer_saved_meanwhile() {
        // Regression: the OCR scanners once saved a startup-time copy
        // wholesale, silently undoing a mem-scan written in between.
        let dir = Scratch::new("update");
        let store = Store::at(&dir.0);
        store.save("c.json", &Counts::from([("memscan".to_string(), 2)])).unwrap();
        assert!(store.update::<Counts>("c.json", |m| m.insert("ocr".into(), 3).is_none()).unwrap());
        let on_disk = store.load::<Counts>("c.json").unwrap().value;
        assert_eq!(on_disk, Counts::from([("memscan".to_string(), 2), ("ocr".to_string(), 3)]));

        // An updater reporting no change doesn't write.
        assert!(!store.update::<Counts>("c.json", |m| { m.clear(); false }).unwrap());
        assert_eq!(store.load::<Counts>("c.json").unwrap().value.len(), 2);
    }

    #[test]
    fn concurrent_updates_lose_nothing_and_readers_never_see_a_torn_file() {
        let dir = Scratch::new("race");
        let store = Store::at(&dir.0);
        store.save("c.json", &Counts::new()).unwrap();
        std::thread::scope(|s| {
            for t in 0..4 {
                let store = store.clone();
                s.spawn(move || {
                    for i in 0..25 {
                        store.update::<Counts>("c.json", |m| m.insert(format!("{t}-{i}"), i).is_none()).unwrap();
                    }
                });
            }
            let store = store.clone();
            s.spawn(move || {
                for _ in 0..200 {
                    assert!(store.load::<Counts>("c.json").is_some(), "torn read");
                }
            });
        });
        assert_eq!(store.load::<Counts>("c.json").unwrap().value.len(), 100);
        assert!(!dir.0.join("c.json.bak").exists());
    }

    #[test]
    fn update_backs_up_an_unparseable_file_and_starts_clean() {
        let dir = Scratch::new("bak");
        let store = Store::at(&dir.0);
        std::fs::write(dir.0.join("c.json"), b"legacy").unwrap();
        assert!(store.update::<Counts>("c.json", |m| m.insert("a".into(), 1).is_none()).unwrap());
        assert_eq!(std::fs::read(dir.0.join("c.json.bak")).unwrap(), b"legacy");
        assert_eq!(store.load::<Counts>("c.json").unwrap().value.len(), 1);
    }

    #[test]
    fn update_leaves_an_unreadable_file_alone() {
        // A directory in the file's place: exists, but reading it fails.
        let dir = Scratch::new("unreadable");
        let store = Store::at(&dir.0);
        std::fs::create_dir(dir.0.join("c.json")).unwrap();
        assert!(store.update::<Counts>("c.json", |_| true).is_err());
        assert!(dir.0.join("c.json").exists());
    }

    #[test]
    fn reset_moves_the_file_aside() {
        let dir = Scratch::new("reset");
        let store = Store::at(&dir.0);
        store.reset("c.json").unwrap();
        store.save("c.json", &1u32).unwrap();
        store.reset("c.json").unwrap();
        assert!(store.load::<u32>("c.json").is_none());
        assert!(dir.0.join("c.json.bak").exists());
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        // No tokio here: `load_or_fetch`'s futures never actually suspend in
        // these tests, so a minimal poll-to-completion executor is enough.
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let mut f = std::pin::pin!(f);
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    fn origin_test_file(tag: &str) -> String {
        let name = format!("wf-cache-test-origin-{tag}-{}.json", std::process::id());
        if let Ok(dir) = cache_dir() {
            let _ = std::fs::remove_file(dir.join(&name));
        }
        name
    }

    #[test]
    fn load_or_fetch_reports_a_fresh_cache_hit_without_fetching() {
        let name = origin_test_file("fresh");
        save_blob(&name, &7u32).unwrap();
        let (v, origin) = run(load_or_fetch::<u32, _>(&name, Duration::from_secs(60), || async {
            panic!("must not fetch while the cache is fresh")
        }))
        .unwrap();
        assert_eq!(v, 7);
        assert!(matches!(origin, Origin::Cache { .. }), "{origin:?}");
    }

    #[test]
    fn load_or_fetch_downloads_and_saves_when_there_is_no_cache() {
        let name = origin_test_file("missing");
        let (v, origin) =
            run(load_or_fetch::<u32, _>(&name, Duration::from_secs(60), || async { Ok(9) })).unwrap();
        assert_eq!((v, origin), (9, Origin::Downloaded));
        assert_eq!(load_blob::<u32>(&name).unwrap().value, 9);
    }

    #[test]
    fn load_or_fetch_refreshes_a_stale_cache() {
        let name = origin_test_file("stale-ok");
        save_blob(&name, &1u32).unwrap();
        let (v, origin) = run(load_or_fetch::<u32, _>(&name, Duration::ZERO, || async { Ok(2) })).unwrap();
        assert_eq!((v, origin), (2, Origin::Downloaded));
    }

    #[test]
    fn load_or_fetch_falls_back_to_a_stale_cache_and_says_why() {
        let name = origin_test_file("stale-fail");
        save_blob(&name, &1u32).unwrap();
        let (v, origin) = run(load_or_fetch::<u32, _>(&name, Duration::ZERO, || async {
            anyhow::bail!("HTTP 503")
        }))
        .unwrap();
        assert_eq!(v, 1);
        match origin {
            Origin::StaleCache { error, .. } => assert!(error.contains("503"), "{error}"),
            other => panic!("expected StaleCache, got {other:?}"),
        }
    }

    #[test]
    fn load_or_fetch_errors_with_neither_cache_nor_network() {
        let name = origin_test_file("none");
        let r = run(load_or_fetch::<u32, _>(&name, Duration::from_secs(60), || async {
            anyhow::bail!("offline")
        }));
        assert!(r.is_err());
    }

    #[test]
    fn origin_describes_itself_for_a_status_line() {
        assert_eq!(Origin::Cache { age: Duration::from_secs(7200) }.describe(), "from cache (2h old)");
        assert_eq!(Origin::Downloaded.describe(), "downloaded");
        assert_eq!(
            Origin::StaleCache { age: Duration::from_secs(90), error: "HTTP 503".into() }.describe(),
            "download failed (HTTP 503) — using cache (1m old)"
        );
    }

    #[test]
    fn age_is_small_for_fresh_entry() {
        let s = Stamped {
            value: 1,
            fetched_at: now_unix(),
        };
        assert!(s.age() < Duration::from_secs(2));
    }
}

//! Small disk-backed caches under `~/.cache/warframe-lite/`.
//!
//! Two shapes:
//! * [`save_blob`] / [`load_blob`] — a single timestamped value (the item
//!   catalogue).
//! * [`KeyedCache`] — a persisted `key → timestamped value` map (per-item
//!   prices), designed to serve **stale data instantly** when the network is
//!   slow, which is what the few-second relic-selection window needs.

use std::collections::HashMap;
use std::path::PathBuf;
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

/// Persist a single value as `<cache_dir>/<name>` with the current timestamp.
pub fn save_blob<V: Serialize>(name: &str, value: &V) -> Result<()> {
    let path = cache_dir()?.join(name);
    let wrapped = StampedRef {
        value,
        fetched_at: now_unix(),
    };
    let bytes = serde_json::to_vec(&wrapped).context("serializing cache blob")?;
    std::fs::write(&path, bytes).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Load a single timestamped value from `<cache_dir>/<name>`, if present/valid.
pub fn load_blob<V: DeserializeOwned>(name: &str) -> Option<Stamped<V>> {
    let path = cache_dir().ok()?.join(name);
    let bytes = std::fs::read(&path).ok()?;
    serde_json::from_slice::<Stamped<V>>(&bytes).ok()
}

/// [`load_blob`], but absent or unparseable (a legacy/foreign format we can no
/// longer trust) falls back to `V::default()` — backing up whatever's on disk
/// under a `.bak` suffix first rather than silently discarding it (ADR-0005's
/// "back up and start clean" precedent, reused for every schema this applies
/// to since).
pub fn load_blob_or_reset<V: DeserializeOwned + Default>(name: &str) -> V {
    if let Some(s) = load_blob::<V>(name) {
        return s.value;
    }
    if let Ok(dir) = cache_dir() {
        let path = dir.join(name);
        if path.exists() {
            let bak = path.with_extension("json.bak");
            if std::fs::rename(&path, &bak).is_ok() {
                tracing::info!("backed up unrecognised {} to {}", path.display(), bak.display());
            }
        }
    }
    V::default()
}

/// Read-modify-write `<cache_dir>/<name>`: load what's on disk *now* (via
/// [`load_blob_or_reset`]), let `f` change it, and save only if `f` returns
/// `true`. Returns whether a save happened.
///
/// For any long-running writer of a file another process also writes (the
/// overlay's OCR scanners vs. `wf-mem`'s mem-scan, both writing
/// `owned-relics.json`/`owned-prime-parts.json`): holding a copy loaded at
/// startup and saving it wholesale silently discards every write made in
/// between. Not a lock — two writers racing inside the same few
/// milliseconds can still lose one update — but it narrows the window from
/// "the overlay's whole uptime" to a single load→save.
pub fn update_blob<V: Serialize + DeserializeOwned + Default>(
    name: &str,
    f: impl FnOnce(&mut V) -> bool,
) -> Result<bool> {
    let mut value: V = load_blob_or_reset(name);
    if !f(&mut value) {
        return Ok(false);
    }
    save_blob(name, &value)?;
    Ok(true)
}

/// A persisted `key → timestamped value` map.
pub struct KeyedCache<V> {
    path: PathBuf,
    map: Mutex<HashMap<String, Stamped<V>>>,
}

impl<V: Serialize + DeserializeOwned + Clone> KeyedCache<V> {
    /// Load a keyed cache from `<cache_dir>/<file_name>` (empty if absent).
    pub fn load(file_name: &str) -> Self {
        let path = cache_dir()
            .map(|d| d.join(file_name))
            .unwrap_or_else(|_| PathBuf::from(file_name));
        let map = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<String, Stamped<V>>>(&b).ok())
            .unwrap_or_default();
        tracing::debug!("loaded {} cached entries from {}", map.len(), path.display());
        Self {
            path,
            map: Mutex::new(map),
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

    /// Persist the whole map to disk (best-effort; logs on failure).
    pub fn save(&self) {
        if let Err(e) = self.try_save() {
            tracing::warn!("failed to persist cache {}: {e:#}", self.path.display());
        }
    }

    fn try_save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let map = self.map.lock().unwrap();
        let bytes = serde_json::to_vec(&*map).context("serializing keyed cache")?;
        std::fs::write(&self.path, bytes).with_context(|| format!("writing {}", self.path.display()))?;
        Ok(())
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
        }
    }

    #[test]
    fn update_blob_preserves_a_write_made_after_the_updater_started() {
        // Regression: the overlay's OCR scanners used to load their owned set
        // once at startup and save that copy wholesale on every change, so a
        // mem-scan written to the same file in between was silently
        // overwritten. `update_blob` must build on what's on disk *now*.
        let name = format!("wf-cache-test-update-{}.json", std::process::id());
        save_blob(&name, &HashMap::from([("stale".to_string(), 1u32)])).unwrap();

        // Another writer (mem-scan) replaces the file wholesale.
        save_blob(&name, &HashMap::from([("memscan".to_string(), 2u32)])).unwrap();

        // The long-running scanner now applies its own reading.
        let saved = update_blob::<HashMap<String, u32>>(&name, |m| {
            m.insert("ocr".to_string(), 3);
            true
        })
        .unwrap();
        assert!(saved);

        let on_disk = load_blob::<HashMap<String, u32>>(&name).unwrap().value;
        assert_eq!(on_disk.get("memscan"), Some(&2), "mem-scan write was clobbered");
        assert_eq!(on_disk.get("ocr"), Some(&3));
        assert_eq!(on_disk.get("stale"), None);

        // An updater reporting no change doesn't write.
        let saved = update_blob::<HashMap<String, u32>>(&name, |m| {
            m.insert("discarded".to_string(), 4);
            false
        })
        .unwrap();
        assert!(!saved);
        assert_eq!(load_blob::<HashMap<String, u32>>(&name).unwrap().value.get("discarded"), None);

        if let Ok(dir) = cache_dir() {
            let _ = std::fs::remove_file(dir.join(&name));
        }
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

//! Values fetched from the network the first time a tab needs them (ADR-0012,
//! ADR-0020).
//!
//! A tab calls [`LazyMap::ensure`] with everything it shows, every frame, and
//! reads back [`LazyMap::get`]. The map decides what actually needs a request:
//! expired prices stay visible during refresh, and failures retry with backoff.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures::stream::{self, StreamExt};
use wf_data::poll::backoff_interval;
use wf_relic::FetchStatus;

/// How many lookups of one batch run at once. A player can own hundreds of
/// distinct relics: one at a time could take minutes on a cold cache, while an
/// unbounded burst would be inconsiderate to warframe.market.
const CONCURRENCY: usize = 8;

/// How many more rounds a batch gives the lookups that failed with nothing to
/// fall back on, and the backoff between rounds. Kept short, since the startup
/// load waits for its batches.
const BATCH_RETRIES: u32 = 2;
const BATCH_RETRY_BASE: Duration = Duration::from_secs(2);
const BATCH_RETRY_CAP: Duration = Duration::from_secs(20);

/// How long an empty result stands before it's fetched again. Tabs ask every
/// frame, so this is what keeps a missing price from being requested dozens of
/// times a second; it's still short enough that a failed first attempt clears
/// up within the session.
const RETRY_COOLDOWN: Duration = Duration::from_secs(45);

/// Ceiling on the cooldown, which doubles with each consecutive *failed* fetch
/// (network error, timeout, a 429 — see [`FetchStatus`]). An empty result from
/// a fetch that worked is retried at the plain cooldown.
const RETRY_CAP: Duration = Duration::from_secs(600);

struct Entry<V> {
    shown: Lazy<V>,
    /// None while a fetch is in flight.
    next_fetch: Option<Instant>,
    failures: u32,
}

/// What a tab can show for one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lazy<V> {
    /// Not fetched yet, or on its way.
    Loading,
    /// Fetched; `None` if there was nothing to be had.
    Ready(Option<V>),
}

/// `key → lazily fetched value`, shared by the UI thread and its fetches.
pub struct LazyMap<V>(Arc<Mutex<HashMap<String, Entry<V>>>>);

impl<V> Clone for LazyMap<V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<V> Default for LazyMap<V> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<V: Copy + Send + 'static> LazyMap<V> {
    pub fn get(&self, key: &str) -> Lazy<V> {
        self.entries().get(key).map_or(Lazy::Loading, |entry| entry.shown)
    }

    /// Whether anything is on its way.
    pub fn is_loading(&self) -> bool {
        self.entries().values().any(|entry| entry.next_fetch.is_none())
    }

    /// Store a value that another map's fetch brought along.
    pub fn put(&self, key: &str, value: Option<V>) {
        self.land(key, value, FetchStatus::Ok, Duration::ZERO, Instant::now());
    }

    /// Fetch whichever of `needed` — `(key, market slug)` pairs — are due, on
    /// `rt`. `lookup` is only called if some are; it runs the batch, typically
    /// through [`fetch_batch`], reporting each result as it lands. Cheap enough
    /// to call every frame.
    pub fn ensure<F>(
        &self,
        rt: &tokio::runtime::Handle,
        needed: Vec<(String, String)>,
        lookup: impl FnOnce(Vec<(String, String)>, Landing<V>) -> F,
    ) where
        F: Future<Output = ()> + Send + 'static,
    {
        let due = self.claim(needed, Instant::now());
        if !due.is_empty() {
            rt.spawn(lookup(due, Landing(self.clone())));
        }
    }

    /// Mark every key of `needed` that is due for a fetch as loading, and
    /// return those.
    fn claim(&self, needed: Vec<(String, String)>, now: Instant) -> Vec<(String, String)> {
        let mut entries = self.entries();
        needed
            .into_iter()
            .filter(|(key, _)| {
                if let Some(entry) = entries.get_mut(key) {
                    if entry.next_fetch.is_none_or(|due| now < due) {
                        return false;
                    }
                    entry.next_fetch = None;
                } else {
                    entries.insert(key.clone(), Entry { shown: Lazy::Loading, next_fetch: None, failures: 0 });
                }
                true
            })
            .collect()
    }

    fn land(&self, key: &str, value: Option<V>, status: FetchStatus, age: Duration, now: Instant) {
        let mut entries = self.entries();
        let previous = entries.get(key);
        let failures = match status {
            FetchStatus::Ok => 0,
            FetchStatus::Failed => previous.map_or(1, |entry| entry.failures + 1),
        };
        let shown = match (status, value, previous.map(|entry| entry.shown)) {
            (FetchStatus::Failed, None, Some(Lazy::Ready(last))) => Lazy::Ready(last),
            _ => Lazy::Ready(value),
        };
        let delay = if failures > 0 || value.is_none() {
            backoff_interval(RETRY_COOLDOWN, failures, RETRY_CAP)
        } else {
            wf_relic::PriceOpts::default().fresh_ttl.saturating_sub(age)
        };
        entries.insert(key.to_string(), Entry { shown, next_fetch: Some(now + delay), failures });
    }

    /// A map already holding these values, for tests.
    #[cfg(test)]
    pub fn of(values: &[(&str, Option<V>)]) -> Self {
        let map = Self::default();
        for (key, value) in values {
            map.land(key, *value, FetchStatus::Ok, Duration::ZERO, Instant::now());
        }
        map
    }

    fn entries(&self) -> MutexGuard<'_, HashMap<String, Entry<V>>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Where a batch started by [`LazyMap::ensure`] puts its results.
pub struct Landing<V>(LazyMap<V>);

impl<V: Copy + Send + 'static> Landing<V> {
    pub fn land(&self, key: &str, value: Option<V>, status: FetchStatus, age: Duration) {
        self.0.land(key, value, status, age, Instant::now());
    }
}

/// Run `lookup` over every `(key, slug)` pair with bounded concurrency, trying
/// those that failed with nothing to fall back on a few more times.
/// `on_result` gets each key's final result exactly once, as it's known.
pub async fn fetch_batch<V, F>(
    inputs: Vec<(String, String)>,
    lookup: impl Fn(String) -> F,
    mut on_result: impl FnMut(&str, &str, Option<V>, FetchStatus),
) where
    F: Future<Output = (Option<V>, FetchStatus)>,
{
    let mut pending = inputs;
    for round in 0..=BATCH_RETRIES {
        if round > 0 {
            tokio::time::sleep(backoff_interval(BATCH_RETRY_BASE, round, BATCH_RETRY_CAP)).await;
        }
        let mut results = stream::iter(std::mem::take(&mut pending))
            .map(|(key, slug)| {
                let result = lookup(slug.clone());
                async move { (key, slug, result.await) }
            })
            .buffer_unordered(CONCURRENCY);
        while let Some((key, slug, (value, status))) = results.next().await {
            if value.is_none() && status == FetchStatus::Failed && round < BATCH_RETRIES {
                pending.push((key, slug));
            } else {
                on_result(&key, &slug, value, status);
            }
        }
        if pending.is_empty() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn needed() -> Vec<(String, String)> {
        vec![("key".to_string(), "slug".to_string())]
    }

    /// Whether `map` would fetch its one key again `after` it landed at `t`.
    fn due(map: &LazyMap<u32>, t: Instant, after: Duration) -> bool {
        !map.claim(needed(), t + after).is_empty()
    }

    #[test]
    fn cached_prices_refresh_at_expiry_and_stay_visible_until_replaced() {
        let (map, t) = (LazyMap::<u32>::default(), Instant::now());
        assert_eq!(map.get("key"), Lazy::Loading);
        assert_eq!(map.claim(needed(), t), needed());
        assert!(map.claim(needed(), t).is_empty(), "in flight");
        let remaining = Duration::from_secs(10);
        let age = wf_relic::PriceOpts::default().fresh_ttl - remaining;
        map.land("key", Some(42), FetchStatus::Ok, age, t);
        assert!(!due(&map, t, remaining / 2));
        assert!(due(&map, t, remaining));
        assert!(!due(&map, t, remaining));
        assert!(map.is_loading());
        assert_eq!(map.get("key"), Lazy::Ready(Some(42)));
        map.land("key", Some(50), FetchStatus::Ok, Duration::ZERO, t + remaining);
        assert_eq!(map.get("key"), Lazy::Ready(Some(50)));
        assert!(!map.is_loading());
    }

    #[test]
    fn stale_fallback_retries_and_survives_a_failed_refresh() {
        let (map, t) = (LazyMap::<u32>::default(), Instant::now());
        map.land("key", Some(42), FetchStatus::Failed, RETRY_CAP, t);
        assert!(!due(&map, t, RETRY_COOLDOWN));
        assert!(due(&map, t, RETRY_COOLDOWN * 2));
        let next = t + RETRY_COOLDOWN * 2;
        map.land("key", None, FetchStatus::Failed, Duration::ZERO, next);
        assert_eq!(map.get("key"), Lazy::Ready(Some(42)));
        assert!(due(&map, next, RETRY_COOLDOWN * 4));
        map.land("key", None, FetchStatus::Ok, Duration::ZERO, next + RETRY_COOLDOWN * 4);
        assert_eq!(map.get("key"), Lazy::Ready(None));
    }

    #[test]
    fn an_empty_result_is_retried_after_the_cooldown() {
        let (map, t) = (LazyMap::<u32>::default(), Instant::now());
        map.land("key", None, FetchStatus::Ok, Duration::ZERO, t);
        assert_eq!(map.get("key"), Lazy::Ready(None));
        assert!(!due(&map, t, RETRY_COOLDOWN / 2));
        assert!(due(&map, t, RETRY_COOLDOWN));
    }

    #[test]
    fn repeated_failures_back_off_up_to_the_cap_until_a_fetch_works() {
        let (map, mut t) = (LazyMap::<u32>::default(), Instant::now());
        for expected in [90, 180, 360, 600, 600].map(Duration::from_secs) {
            map.claim(needed(), t);
            map.land("key", None, FetchStatus::Failed, Duration::ZERO, t);
            assert!(!due(&map, t, expected - Duration::from_secs(1)), "{expected:?}");
            t += expected;
        }
        map.claim(needed(), t);
        map.land("key", None, FetchStatus::Ok, Duration::ZERO, t);
        assert!(due(&map, t, RETRY_COOLDOWN));
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_retries_only_outright_failures_and_reports_each_key_once() {
        let calls = AtomicU32::new(0);
        let mut results = Vec::new();
        let inputs = ["flaky", "dead", "stale", "empty"].map(|k| (k.to_string(), k.to_string())).to_vec();
        fetch_batch(
            inputs,
            |slug| {
                let call = calls.fetch_add(1, Ordering::Relaxed);
                async move {
                    match slug.as_str() {
                        "flaky" if call >= 4 => (Some(1), FetchStatus::Ok),
                        "stale" => (Some(2), FetchStatus::Failed),
                        "empty" => (None, FetchStatus::Ok),
                        _ => (None, FetchStatus::Failed),
                    }
                }
            },
            |key, _, value, status| results.push((key.to_string(), value, status)),
        )
        .await;
        results.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            results,
            [
                ("dead".to_string(), None, FetchStatus::Failed),
                ("empty".to_string(), None, FetchStatus::Ok),
                ("flaky".to_string(), Some(1), FetchStatus::Ok),
                ("stale".to_string(), Some(2), FetchStatus::Failed),
            ]
        );
        assert_eq!(calls.into_inner(), 4 + 2 + 1);
    }
}

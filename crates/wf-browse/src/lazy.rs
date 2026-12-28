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

/// Initial retry interval for a failed lookup.
const RETRY_COOLDOWN: Duration = Duration::from_secs(45);

/// Upper bound on the backoff after consecutive failures.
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

impl<V: Clone + Send + 'static> LazyMap<V> {
    pub fn get(&self, key: &str) -> Lazy<V> {
        self.entries().get(key).map_or(Lazy::Loading, |entry| entry.shown.clone())
    }

    pub fn seed(&self, key: String, value: V, remaining: Duration) {
        self.entries().entry(key).or_insert_with(|| Entry {
            shown: Lazy::Ready(Some(value)), next_fetch: Some(Instant::now() + remaining), failures: 0,
        });
    }

    pub fn is_fresh(&self, key: &str) -> bool {
        self.entries().get(key).is_some_and(|entry| {
            entry.failures == 0 && entry.next_fetch.is_some_and(|due| due > Instant::now())
        })
    }

    /// Whether anything is on its way.
    pub fn is_loading(&self) -> bool {
        self.entries().values().any(|entry| entry.next_fetch.is_none())
    }

    /// Store a value that another map's fetch brought along.
    pub fn put(&self, key: &str, value: Option<V>) {
        self.land(key, value, FetchStatus::Ok, wf_relic::BROWSE_TTL, Instant::now());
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

    fn land(&self, key: &str, value: Option<V>, status: FetchStatus, remaining: Duration, now: Instant) {
        let mut entries = self.entries();
        let previous = entries.get(key);
        let failures = match status {
            FetchStatus::Ok => 0,
            FetchStatus::Failed => previous.map_or(1, |entry| entry.failures + 1),
        };
        let shown = match (status, value, previous.map(|entry| entry.shown.clone())) {
            (FetchStatus::Failed, None, Some(Lazy::Ready(last))) => Lazy::Ready(last),
            (_, value, _) => Lazy::Ready(value),
        };
        let delay = if failures > 0 {
            backoff_interval(RETRY_COOLDOWN, failures, RETRY_CAP)
        } else {
            remaining
        };
        entries.insert(key.to_string(), Entry { shown, next_fetch: Some(now + delay), failures });
    }

    /// A map already holding these values, for tests.
    #[cfg(test)]
    pub fn of(values: &[(&str, Option<V>)]) -> Self {
        let map = Self::default();
        for (key, value) in values {
            map.land(key, value.clone(), FetchStatus::Ok, wf_relic::BROWSE_TTL, Instant::now());
        }
        map
    }

    fn entries(&self) -> MutexGuard<'_, HashMap<String, Entry<V>>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Where a batch started by [`LazyMap::ensure`] puts its results.
pub struct Landing<V>(LazyMap<V>);

impl<V: Clone + Send + 'static> Landing<V> {
    /// Show the last known value while keeping this key claimed.
    pub fn preview(&self, key: &str, value: Option<V>) {
        if let Some(entry) = self.0.entries().get_mut(key) {
            if matches!(entry.shown, Lazy::Loading) {
                entry.shown = Lazy::Ready(value);
            }
        }
    }

    pub fn land(&self, key: &str, value: Option<V>, status: FetchStatus, remaining: Duration) {
        self.0.land(key, value, status, remaining, Instant::now());
    }
}

/// Report each lookup once. The map owns the retry schedule.
pub async fn fetch_batch<V, F>(
    inputs: Vec<(String, String)>,
    lookup: impl Fn(String) -> F,
    mut on_result: impl FnMut(&str, &str, Option<V>, FetchStatus),
) where
    F: Future<Output = (Option<V>, FetchStatus)>,
{
    let mut results = stream::iter(inputs)
        .map(|(key, slug)| {
            let result = lookup(slug.clone());
            async move { (key, slug, result.await) }
        })
        .buffer_unordered(CONCURRENCY);
    while let Some((key, slug, (value, status))) = results.next().await {
        on_result(&key, &slug, value, status);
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
    fn stale_preview_keeps_the_refresh_in_flight() {
        let (map, t) = (LazyMap::<u32>::default(), Instant::now());
        map.claim(needed(), t);
        Landing(map.clone()).preview("key", Some(42));
        assert_eq!(map.get("key"), Lazy::Ready(Some(42)));
        assert!(map.is_loading());
        assert!(map.claim(needed(), t).is_empty());
    }

    #[test]
    fn cached_prices_refresh_at_expiry_and_stay_visible_until_replaced() {
        let (map, t) = (LazyMap::<u32>::default(), Instant::now());
        assert_eq!(map.get("key"), Lazy::Loading);
        assert_eq!(map.claim(needed(), t), needed());
        assert!(map.claim(needed(), t).is_empty(), "in flight");
        let remaining = Duration::from_secs(10);
        map.land("key", Some(42), FetchStatus::Ok, remaining, t);
        assert!(map.is_fresh("key"));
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
        assert!(!map.is_fresh("key"));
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
    fn empty_markets_wait_for_expiry() {
        let (map, t) = (LazyMap::<u32>::default(), Instant::now());
        map.land("key", None, FetchStatus::Ok, wf_relic::SIX_HOURS, t);
        assert_eq!(map.get("key"), Lazy::Ready(None));
        assert!(!due(&map, t, wf_relic::SIX_HOURS - Duration::from_secs(1)));
        assert!(due(&map, t, wf_relic::SIX_HOURS));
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
        map.land("key", None, FetchStatus::Ok, wf_relic::SIX_HOURS, t);
        assert!(due(&map, t, wf_relic::SIX_HOURS));
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_leaves_retries_to_the_map() {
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
                ("flaky".to_string(), None, FetchStatus::Failed),
                ("stale".to_string(), Some(2), FetchStatus::Failed),
            ]
        );
        assert_eq!(calls.into_inner(), 4);
    }

    #[test]
    fn disk_snapshot_respects_expiry_and_in_flight_claims() {
        let map = LazyMap::<u32>::default();
        map.seed("key".into(), 1, Duration::ZERO);
        assert_eq!(map.get("key"), Lazy::Ready(Some(1)));
        assert!(!map.is_fresh("key"));
        assert_eq!(map.claim(needed(), Instant::now()), needed());
        map.seed("key".into(), 2, Duration::from_secs(60));
        assert!(map.is_loading());
        assert_eq!(map.get("key"), Lazy::Ready(Some(1)));
    }

}

use crate::{market::PriceSummary, rate_limit::TokenBucket};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tokio::sync::{Notify, OnceCell};

type Pending = HashMap<(String, String), Weak<Request>>;
static PENDING: LazyLock<Mutex<Pending>> = LazyLock::new(Mutex::default);
static RATE: LazyLock<TokenBucket> = LazyLock::new(|| TokenBucket::new(3, Duration::from_secs(1)));
static BACKGROUND: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
struct Request {
    result: OnceCell<Result<PriceSummary, String>>,
    promote: Notify,
}

fn pending(platform: &str, slug: &str) -> Arc<Request> {
    let mut map = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    map.retain(|_, request| request.strong_count() > 0);
    let entry = map.entry((platform.into(), slug.into())).or_default();
    entry.upgrade().unwrap_or_else(|| {
        let request = Arc::new(Request::default());
        *entry = Arc::downgrade(&request);
        request
    })
}

pub(crate) async fn lookup(
    platform: &str,
    slug: &str,
    urgent: bool,
    fetch: impl std::future::Future<Output = anyhow::Result<PriceSummary>>,
) -> anyhow::Result<PriceSummary> {
    let request = pending(platform, slug);
    if urgent {
        request.promote.notify_one();
    }
    request
        .result
        .get_or_init(|| async {
            // Only the front of the background queue competes with reward cards for tokens.
            let guard = tokio::select! {
                biased;
                _ = request.promote.notified() => None,
                guard = BACKGROUND.lock() => Some(guard),
            };
            RATE.acquire().await;
            drop(guard);
            fetch.await.map_err(|e| format!("{e:#}"))
        })
        .await
        .clone()
        .map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn promoted_request_shares_the_background_result() {
        let background = lookup("pc", "shared", false, async {
            tokio::task::yield_now().await;
            Ok(PriceSummary {
                lowest_sell: Some(42),
                ..Default::default()
            })
        });
        let reward = lookup("pc", "shared", true, async {
            panic!("duplicate fetch");
        });
        let (a, b) = tokio::join!(biased; background, reward);
        assert_eq!(a.unwrap().lowest_sell, Some(42));
        assert_eq!(b.unwrap().lowest_sell, Some(42));
    }

    #[test]
    fn overlapping_requests_share_only_the_same_platform_and_slug() {
        let a = pending("pc", "part");
        assert!(Arc::ptr_eq(&a, &pending("pc", "part")));
        assert!(!Arc::ptr_eq(&a, &pending("pc", "set")));
        assert!(!Arc::ptr_eq(&a, &pending("switch", "part")));
        let weak = Arc::downgrade(&a);
        drop(a);
        assert!(weak.upgrade().is_none());
    }
}

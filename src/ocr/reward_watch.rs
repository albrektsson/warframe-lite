//! When to look for the post-mission reward screen, and when a look has seen
//! enough. Capture, OCR and the log are the caller's; nothing here needs a
//! screen.

use std::time::{Duration, Instant};

/// How long after a relic crack (or a reward-screen line) to keep looking.
/// Covers the ~1min crack→screen gap, log-flush lag, and the player bringing
/// the screen up manually (Tab / progress).
const LOOK_FOR: Duration = Duration::from_secs(150);

/// How long after showing a reward to leave the screen alone, so the same 15s
/// screen isn't shown repeatedly.
const REST: Duration = Duration::from_secs(20);

/// Fewer resolved names than this isn't the reward screen: it isn't up yet, or
/// something else on screen happened to match.
pub(crate) const MIN_REWARDS: usize = 2;

/// How many more times to read a screen once it's found, and how far apart.
const SETTLE_READS: u32 = 5;
const SETTLE_GAP: Duration = Duration::from_millis(300);

/// How long to wait between looks: when the screen is due, and otherwise.
const LOOK_GAP_DUE: Duration = Duration::from_millis(100);
const LOOK_GAP: Duration = Duration::from_millis(500);

/// When the reward screen is due after a round ends, with a little slack.
const DUE: std::ops::Range<Duration> = Duration::from_millis(4500)..Duration::from_secs(10);

/// Whether now is a time to look for the reward screen.
#[derive(Default)]
pub(crate) struct RewardWatch {
    look_until: Option<Instant>,
    rest_until: Option<Instant>,
    looked: Option<Instant>,
    round_over: Option<Instant>,
}

impl RewardWatch {
    /// The log mentioned a relic crack or the reward screen. Returns whether
    /// this starts a new watch rather than extending one.
    pub(crate) fn relic_activity(&mut self, now: Instant) -> bool {
        let watching = self.watching(now);
        self.look_until = Some(now + LOOK_FOR);
        !watching
    }

    /// A round of a fissure mission ended at `at`.
    pub(crate) fn round_over(&mut self, at: Instant) {
        self.round_over = Some(at);
    }

    pub(crate) fn should_look(&self, now: Instant) -> bool {
        let due = self.round_over.is_some_and(|at| DUE.contains(&now.saturating_duration_since(at)));
        let gap = if due { LOOK_GAP_DUE } else { LOOK_GAP };
        self.watching(now)
            && self.rest_until.is_none_or(|until| now >= until)
            && self.looked.is_none_or(|at| now >= at + gap)
    }

    /// The screen was looked at, whatever it showed.
    pub(crate) fn looked(&mut self, now: Instant) {
        self.looked = Some(now);
    }

    /// A reward was put on the overlay.
    pub(crate) fn shown(&mut self, now: Instant) {
        self.rest_until = Some(now + REST);
    }

    fn watching(&self, now: Instant) -> bool {
        self.look_until.is_some_and(|until| now < until)
    }
}

/// Show the first read immediately. Only a larger set of cards supersedes
/// it while the entrance animation finishes.
pub(crate) async fn settle_rewards<F>(
    first: Vec<String>,
    mut read: impl FnMut() -> F,
    mut show: impl FnMut(Vec<String>),
) where
    F: std::future::Future<Output = Option<Vec<String>>>,
{
    let mut count = first.len();
    show(first);
    for _ in 0..SETTLE_READS {
        if count >= 4 {
            break;
        }
        tokio::time::sleep(SETTLE_GAP).await;
        if let Some(names) = read().await.filter(|names| names.len() > count) {
            count = names.len();
            show(names);
        }
    }
}

pub(super) struct PriceUpdate {
    pub slug: String,
    pub plat: Option<u32>,
}

/// Price each market item once per screen, even if multiple slots offer it.
/// Returns whether any lookup fetched a new price.
pub(crate) async fn price_rewards<F>(
    mut cards: tokio::sync::mpsc::UnboundedReceiver<Vec<String>>,
    mut resolve: impl FnMut(&str) -> wf_relic::RewardEval,
    mut fetch: impl FnMut(String) -> Option<F>,
    mut show: impl FnMut(&[wf_relic::RewardEval]),
) -> bool
where
    F: std::future::Future<Output = Option<PriceUpdate>> + Send + 'static,
{
    let mut resolved = std::collections::HashMap::<String, wf_relic::RewardEval>::new();
    let mut asked = std::collections::HashSet::new();
    let mut pending = tokio::task::JoinSet::new();
    let mut names = Vec::new();
    let mut changed = false;
    loop {
        tokio::select! {
            Some(next) = cards.recv() => {
                names = next;
                for name in &names {
                    let row = resolved.entry(name.clone()).or_insert_with_key(|name| resolve(name));
                    let Some(slug) = &row.slug else { continue };
                    if asked.insert(slug.clone()) {
                        if let Some(request) = fetch(slug.clone()) {
                            pending.spawn(request);
                        }
                    }
                }
            }
            Some(result) = pending.join_next(), if !pending.is_empty() => {
                let update = match result {
                    Ok(Some(update)) => update,
                    Ok(None) => continue,
                    Err(e) => {
                        tracing::warn!("reward price task failed: {e}");
                        continue;
                    }
                };
                changed = true;
                let mut redraw = false;
                for row in resolved.values_mut() {
                    if row.slug.as_ref() == Some(&update.slug) && row.plat != update.plat {
                        row.plat = update.plat;
                        redraw = true;
                    }
                }
                if !redraw {
                    continue;
                }
            }
            else => return changed,
        }
        let rows: Vec<_> = names.iter().map(|name| resolved[name].clone()).collect();
        show(&rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn looks_only_for_a_while_after_relic_activity() {
        let mut watch = RewardWatch::default();
        let t = Instant::now();
        assert!(!watch.should_look(t));
        assert!(watch.relic_activity(t));
        assert!(watch.should_look(t));
        assert!(watch.should_look(t + LOOK_FOR - SECOND));
        assert!(!watch.should_look(t + LOOK_FOR));
    }

    #[test]
    fn more_activity_extends_the_watch() {
        let mut watch = RewardWatch::default();
        let t = Instant::now();
        watch.relic_activity(t);
        assert!(!watch.relic_activity(t + 60 * SECOND));
        assert!(watch.should_look(t + LOOK_FOR + 59 * SECOND));
        // Once it has run out, activity starts a new one.
        assert!(watch.relic_activity(t + LOOK_FOR + 60 * SECOND));
    }

    #[test]
    fn rests_after_showing_a_reward_even_if_the_log_repeats_itself() {
        let mut watch = RewardWatch::default();
        let t = Instant::now();
        watch.relic_activity(t);
        watch.shown(t);
        watch.relic_activity(t + SECOND);
        assert!(!watch.should_look(t + REST - SECOND));
        // The next round of an endless fissure still gets its screen read.
        assert!(watch.should_look(t + REST));
    }

    #[test]
    fn looks_more_often_when_the_screen_is_due() {
        let mut watch = RewardWatch::default();
        let t = Instant::now();
        watch.relic_activity(t);
        watch.round_over(t);
        for (at, gap) in [(SECOND, LOOK_GAP), (5 * SECOND, LOOK_GAP_DUE), (11 * SECOND, LOOK_GAP)] {
            watch.looked(t + at);
            assert!(!watch.should_look(t + at + gap - Duration::from_millis(1)));
            assert!(watch.should_look(t + at + gap));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn rewards_show_at_once_and_a_card_still_fanning_in_joins_them() {
        // Including a failed capture, and a worse read after the best one.
        let names = |n: usize| ["a", "b", "c", "d"][..n].iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (start, mut shown) = (tokio::time::Instant::now(), Vec::new());
        let mut reads = [None, Some(names(4)), Some(names(2))].into_iter();
        settle_rewards(
            names(3),
            || std::future::ready(reads.next().flatten()),
            |names| shown.push((start.elapsed(), names.len())),
        )
        .await;
        assert_eq!(shown, [(Duration::ZERO, 3), (SETTLE_GAP * 2, 4)]);
        assert_eq!(reads.len(), 1);
    }

    fn card(name: &str) -> wf_relic::RewardEval {
        wf_relic::RewardEval {
            ocr: name.into(),
            matched_name: Some(name.into()),
            slug: (name != "forma").then(|| name.to_lowercase()),
            score: 1.0,
            ducats: None,
            plat: Some(5),
            vaulted: false,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn late_cards_are_priced_while_the_first_request_is_still_pending() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut requests = Vec::new();
        let mut resolved = Vec::new();
        let mut shown = Vec::new();
        let start = tokio::time::Instant::now();
        let settle = settle_rewards(
            vec!["A".into(), "a".into()],
            || std::future::ready(Some(vec!["b".into(), "A".into(), "a".into(), "forma".into()])),
            move |names| tx.send(names).unwrap(),
        );
        let prices = price_rewards(
            rx,
            |name| {
                resolved.push(name.to_string());
                card(name)
            },
            |slug| {
                requests.push(slug.clone());
                Some(async move {
                    if slug == "a" {
                        tokio::time::sleep(SECOND).await;
                    }
                    let plat = Some(if slug == "a" { 20 } else { 10 });
                    Some(PriceUpdate { slug, plat })
                })
            },
            |rows| shown.push((start.elapsed(), rows.iter().map(|r| r.plat.unwrap()).collect::<Vec<_>>())),
        );
        let ((), changed) = tokio::join!(settle, prices);
        assert!(changed);
        assert_eq!(requests, ["a", "b"]);
        assert_eq!(resolved, ["A", "a", "b", "forma"]);
        assert_eq!(shown, [
            (Duration::ZERO, vec![5, 5]),
            (SETTLE_GAP, vec![5, 5, 5, 5]),
            (SETTLE_GAP, vec![10, 5, 5, 5]),
            (SECOND, vec![10, 20, 20, 5]),
        ]);
    }

    #[tokio::test]
    async fn fresh_prices_and_failed_requests_need_no_save_or_repeat_draw() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(vec!["fresh".into(), "stale".into()]).unwrap();
        drop(tx);
        let mut shown = 0;
        let changed = price_rewards(
            rx,
            card,
            |slug| (slug == "stale").then_some(std::future::ready(None)),
            |rows| {
                shown += 1;
                assert_eq!(rows[1].plat, Some(5));
            },
        ).await;
        assert!(!changed);
        assert_eq!(shown, 1);
    }
}

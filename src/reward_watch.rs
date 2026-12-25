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
const SETTLE_READS: u32 = 3;
const SETTLE_GAP: Duration = Duration::from_millis(200);

/// Whether now is a time to look for the reward screen.
#[derive(Default)]
pub(crate) struct RewardWatch {
    look_until: Option<Instant>,
    rest_until: Option<Instant>,
}

impl RewardWatch {
    /// The log mentioned a relic crack or the reward screen. Returns whether
    /// this starts a new watch rather than extending one.
    pub(crate) fn relic_activity(&mut self, now: Instant) -> bool {
        let watching = self.watching(now);
        self.look_until = Some(now + LOOK_FOR);
        !watching
    }

    pub(crate) fn should_look(&self, now: Instant) -> bool {
        self.watching(now) && self.rest_until.is_none_or(|until| now >= until)
    }

    /// A reward was put on the overlay.
    pub(crate) fn shown(&mut self, now: Instant) {
        self.rest_until = Some(now + REST);
    }

    fn watching(&self, now: Instant) -> bool {
        self.look_until.is_some_and(|until| now < until)
    }
}

/// Look once with `read`, which returns the reward names it could resolve or
/// `None` if it couldn't look at all. `None` if the reward screen isn't up.
///
/// The reward cards fan in with a brief entrance animation, so the first hit
/// can catch the screen mid-render with a card's text not yet legible (see the
/// "only detected 3 of 4 parts" report). Hence a few more reads once the screen
/// is found, keeping whichever resolved the most.
pub(crate) async fn read_rewards<F>(mut read: impl FnMut() -> F) -> Option<Vec<String>>
where
    F: std::future::Future<Output = Option<Vec<String>>>,
{
    let mut best = read().await.filter(|names| names.len() >= MIN_REWARDS)?;
    for _ in 0..SETTLE_READS {
        tokio::time::sleep(SETTLE_GAP).await;
        if let Some(names) = read().await {
            if names.len() > best.len() {
                best = names;
            }
        }
    }
    Some(best)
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

    /// The result of reading a screen whose successive reads resolve `reads`,
    /// and how many reads it took.
    async fn reading(reads: &[Option<&[&str]>]) -> (Option<Vec<String>>, usize) {
        let mut next = 0;
        let result = read_rewards(|| {
            let names = reads.get(next).copied().flatten();
            next += 1;
            std::future::ready(names.map(|n| n.iter().map(|s| s.to_string()).collect()))
        })
        .await;
        (result, next)
    }

    #[tokio::test(start_paused = true)]
    async fn a_card_that_was_still_fanning_in_is_picked_up() {
        // Including a failed capture, and a worse read after the best one.
        let (names, reads) =
            reading(&[Some(&["a", "b", "c"]), None, Some(&["a", "b", "c", "d"]), Some(&["a", "b"])]).await;
        assert_eq!(names.unwrap(), ["a", "b", "c", "d"]);
        assert_eq!(reads, 4);
    }

    #[tokio::test(start_paused = true)]
    async fn anything_but_the_reward_screen_is_left_after_one_read() {
        for read in [None, Some(&[][..]), Some(&["a"][..])] {
            assert_eq!(reading(&[read, Some(&["a", "b"])]).await, (None, 1));
        }
    }
}

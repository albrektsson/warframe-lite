//! When a log line was really written.

use std::time::{Duration, Instant};

/// A timestamp this far behind the latest one is from a restarted game.
const RESTARTED: f64 = 60.0;

/// Turns the log's timestamps, seconds since the game started, into moments.
///
/// The game writes its log out in blocks, so in a quiet moment a line can be
/// seconds old by the time it's read. No line is read before it's written, so
/// the promptest one seen so far gives the start of the game.
#[derive(Default)]
pub struct LogClock {
    started: Option<Instant>,
    latest: f64,
}

impl LogClock {
    /// When a line stamped `secs` and read at `now` was written.
    pub fn written(&mut self, secs: f64, now: Instant) -> Instant {
        if secs < self.latest - RESTARTED {
            *self = Self::default();
        }
        self.latest = self.latest.max(secs);
        let Some(age) = Duration::try_from_secs_f64(secs).ok() else { return now };
        let Some(started) = now.checked_sub(age) else { return now };
        let started = self.started.map_or(started, |known| known.min(started));
        self.started = Some(started);
        started + age
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn a_line_read_late_is_dated_by_a_prompt_one() {
        let (mut clock, start) = (LogClock::default(), Instant::now());
        assert_eq!(clock.written(1.0, start + secs(1.0)), start + secs(1.0));
        assert_eq!(clock.written(10.0, start + secs(18.0)), start + secs(10.0));
    }

    #[test]
    fn a_prompter_line_corrects_the_clock() {
        let (mut clock, start) = (LogClock::default(), Instant::now());
        assert_eq!(clock.written(1.0, start + secs(4.0)), start + secs(4.0));
        assert_eq!(clock.written(2.0, start + secs(2.0)), start + secs(2.0));
        assert_eq!(clock.written(3.0, start + secs(6.0)), start + secs(3.0));
    }

    #[test]
    fn a_restarted_game_starts_the_clock_again() {
        let (mut clock, start) = (LogClock::default(), Instant::now());
        clock.written(5000.0, start + secs(5000.0));
        assert_eq!(clock.written(2.0, start + secs(6000.0)), start + secs(6000.0));
    }
}

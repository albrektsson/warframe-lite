//! Which relic grid the game has on screen, worked out from the order of its
//! log lines. Capture, OCR and the log are the caller's; nothing here needs a
//! screen.

use std::time::{Duration, Instant};

use crate::ee_log::Event;

/// How long to keep scanning after the Void Relics screen last filled its grid.
const SCAN_FOR: Duration = Duration::from_secs(180);

/// The relic picker's countdown. No other screen's is this long.
const PICKER_SECONDS: u32 = 20;

/// How long the picker can be up before its own countdown starts: until every
/// player has chosen to stay, for which they get 15s.
const COUNTDOWN_FOLLOWS: Duration = Duration::from_secs(20);

/// Slack on top of a countdown's length, in case the line saying it closed
/// never comes.
const SLACK: Duration = Duration::from_secs(5);

/// A screen that shows relics as a grid of cards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RelicGrid {
    /// The Void Relics management screen.
    #[default]
    VoidRelics,
    /// The relic picker between rotations of an endless fissure mission.
    Picker,
}

/// What the relic scan should do from now on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    Until(Instant, RelicGrid),
    Stop,
}

#[derive(Default)]
pub(crate) struct RelicGridWatch {
    filled: Option<Instant>,
    /// When the running countdown is over at the latest.
    countdown_until: Option<Instant>,
    picker: bool,
}

impl RelicGridWatch {
    /// Take in one log event. `None` if it changes nothing for the relic scan.
    ///
    /// Both screens log the same line when their grid fills. The picker's fills
    /// while the "stay or extract" countdown still runs, or just before its own
    /// starts; the Void Relics screen has no countdowns.
    pub(crate) fn event(&mut self, event: &Event, now: Instant) -> Option<Scan> {
        match event {
            Event::RelicInventoryOpen => {
                self.filled = Some(now);
                let countdown = self.countdown_until.filter(|until| now < *until);
                self.picker = countdown.is_some();
                Some(match countdown {
                    Some(until) => Scan::Until(until, RelicGrid::Picker),
                    None => Scan::Until(now + SCAN_FOR, RelicGrid::VoidRelics),
                })
            }
            Event::RelicCountdownStarted(seconds) => {
                let until = now + Duration::from_secs((*seconds).into()) + SLACK;
                self.countdown_until = Some(until);
                let just_filled = self.filled.is_some_and(|at| now.duration_since(at) <= COUNTDOWN_FOLLOWS);
                self.picker = *seconds == PICKER_SECONDS && just_filled;
                self.picker.then_some(Scan::Until(until, RelicGrid::Picker))
            }
            Event::RelicCountdownClosed => {
                self.countdown_until = None;
                std::mem::take(&mut self.picker).then_some(Scan::Stop)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// Feed `log` to `watch` in the log's own time, counted from `start`, and
    /// return the last thing each line changed.
    fn read(watch: &mut RelicGridWatch, start: Instant, log: &str) -> Vec<(f64, &'static str)> {
        let mut changes = Vec::new();
        for line in log.lines() {
            let at: f64 = line.split(' ').next().unwrap().parse().unwrap();
            let event = crate::ee_log::event_from_line(line).expect(line);
            let what = match watch.event(&event, start + Duration::from_secs_f64(at)) {
                Some(Scan::Until(_, RelicGrid::Picker)) => "picker",
                Some(Scan::Until(_, RelicGrid::VoidRelics)) => "void relics",
                Some(Scan::Stop) => "stop",
                None => continue,
            };
            changes.push((at, what));
        }
        changes
    }

    #[test]
    fn follows_a_real_rotation() {
        // Captured 2026-12-25: rewards, stay or extract, picker, relic chosen.
        let log = "\
776.640 Script [Info]: ProjectionsCountdown.lua: Relic timer closed
776.642 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15
791.641 Script [Info]: ProjectionsCountdown.lua: Relic timer closed
791.641 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t0
791.656 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15
794.371 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGrid
794.372 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGridEnd
795.703 Script [Info]: ProjectionsCountdown.lua: Relic timer closed
795.703 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t20
801.883 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t0
801.884 Script [Info]: ProjectionsCountdown.lua: Initialize timer false\t5
801.888 Script [Info]: ProjectionsCountdown.lua: Relic timer closed
806.883 Script [Info]: ProjectionsCountdown.lua: Relic timer closed";
        assert_eq!(
            read(&mut RelicGridWatch::default(), Instant::now(), log),
            [(794.371, "picker"), (794.372, "picker"), (795.703, "stop"), (795.703, "picker"), (801.883, "stop")]
        );
    }

    #[test]
    fn the_grid_can_fill_just_before_the_pickers_countdown() {
        // Captured 2026-11-23.
        let log = "\
5652.102 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGrid
5652.157 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t20
5652.202 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGridEnd";
        assert_eq!(
            read(&mut RelicGridWatch::default(), Instant::now(), log),
            [(5652.102, "void relics"), (5652.157, "picker"), (5652.202, "picker")]
        );
    }

    #[test]
    fn other_countdowns_leave_the_void_relics_screen_alone() {
        let log = "\
100.0 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15
103.0 Script [Info]: ProjectionsCountdown.lua: Relic timer closed
110.0 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGrid
112.0 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15
115.0 Script [Info]: ProjectionsCountdown.lua: Relic timer closed
200.0 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t20";
        assert_eq!(read(&mut RelicGridWatch::default(), Instant::now(), log), [(110.0, "void relics")]);
    }

    #[test]
    fn a_scan_ends_by_itself_if_the_closing_is_never_logged() {
        let mut watch = RelicGridWatch::default();
        let t = Instant::now();
        assert_eq!(
            watch.event(&Event::RelicInventoryOpen, t),
            Some(Scan::Until(t + SCAN_FOR, RelicGrid::VoidRelics))
        );
        let until = t + 20 * SECOND + SLACK;
        assert_eq!(
            watch.event(&Event::RelicCountdownStarted(20), t),
            Some(Scan::Until(until, RelicGrid::Picker))
        );
        assert_eq!(
            watch.event(&Event::RelicInventoryOpen, until),
            Some(Scan::Until(until + SCAN_FOR, RelicGrid::VoidRelics))
        );
    }
}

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

/// How long after a round ends the picker opens for a player who had no relic
/// in, and how long after the rewards come in for everyone else.
const AFTER_ROUND: Duration = Duration::from_secs(5);
const AFTER_REWARDS: Duration = Duration::from_secs(15);

/// How far off the picker's opening can be from when it was expected: early by
/// what the clock is off, late by the time players get to stay or extract.
const EARLY: Duration = Duration::from_secs(1);
const LATE: Duration = Duration::from_secs(20);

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
    /// The picker should be opening, but the log hasn't said so yet.
    ExpectPicker(Instant),
    Stop,
}

#[derive(Default)]
pub(crate) struct RelicGridWatch {
    filled: Option<Instant>,
    /// When the running countdown is over at the latest.
    countdown_until: Option<Instant>,
    picker: bool,
    /// When the picker should open, going by what came before it.
    expected: Option<Instant>,
    /// Whether a scan was started on that expectation alone.
    guessing: bool,
}

impl RelicGridWatch {
    /// Take in one log event, logged at `now`. `None` if it changes nothing for
    /// the relic scan.
    ///
    /// Both screens log the same line when their grid fills. The picker's fills
    /// while the "stay or extract" countdown still runs, or just before its own
    /// starts; the Void Relics screen has no countdowns.
    pub(crate) fn event(&mut self, event: &Event, now: Instant) -> Option<Scan> {
        match event {
            Event::RelicInventoryOpen => {
                self.filled = Some(now);
                let countdown = self.countdown_until.filter(|until| now < *until);
                let expected = self.expected.filter(|at| now + EARLY >= *at && now < *at + LATE);
                let picker_until = countdown.or(expected.map(|_| now + COUNTDOWN_FOLLOWS + SLACK));
                self.picker = picker_until.is_some();
                self.guessing = false;
                Some(match picker_until {
                    Some(until) => Scan::Until(until, RelicGrid::Picker),
                    None => Scan::Until(now + SCAN_FOR, RelicGrid::VoidRelics),
                })
            }
            Event::RelicCountdownStarted(seconds) => {
                let until = now + Duration::from_secs((*seconds).into()) + SLACK;
                self.countdown_until = Some(until);
                let just_filled = self.filled.is_some_and(|at| now.duration_since(at) <= COUNTDOWN_FOLLOWS);
                self.picker = *seconds == PICKER_SECONDS && just_filled;
                if self.picker {
                    self.expected = None;
                    self.guessing = false;
                }
                self.picker.then_some(Scan::Until(until, RelicGrid::Picker))
            }
            Event::RelicRoundOver => self.expect(now + AFTER_ROUND),
            Event::RelicRewardsIn => self.expect(now + AFTER_REWARDS),
            Event::RelicCountdownClosed => {
                self.countdown_until = None;
                std::mem::take(&mut self.picker).then_some(Scan::Stop)
            }
            _ => None,
        }
    }

    /// Start scanning once the picker should be open. The game holds its log
    /// back, so the line saying it's open can come many seconds into the 20
    /// that the player has.
    pub(crate) fn due(&mut self, now: Instant) -> Option<Scan> {
        let at = self.expected.filter(|at| (*at..*at + LATE).contains(&now))?;
        if self.picker || self.guessing {
            return None;
        }
        self.guessing = true;
        Some(Scan::ExpectPicker(at + LATE))
    }

    fn expect(&mut self, at: Instant) -> Option<Scan> {
        self.expected = Some(at);
        std::mem::take(&mut self.guessing).then_some(Scan::Stop)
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
                Some(Scan::ExpectPicker(_)) => unreachable!("events never start a guess"),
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
    fn the_picker_is_expected_before_the_log_mentions_it() {
        // Captured 2026-12-26: rewards, then the picker as soon as they close.
        let before = "\
2132.421 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI
2132.426 Script [Info]: ProjectionsCountdown.lua: Initialize timer true\t5
2137.771 Script [Info]: ProjectionRewardChoice.lua: Got rewards
2137.774 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t15";
        let after = "\
2152.770 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t0
2152.813 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGrid
2152.815 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGridEnd
2152.879 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t20
2162.817 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t0";
        let (mut watch, start) = (RelicGridWatch::default(), Instant::now());
        let at = |secs| start + Duration::from_secs_f64(secs);
        assert_eq!(read(&mut watch, start, before), []);
        assert_eq!(watch.due(at(2152.7)), None);
        assert_eq!(watch.due(at(2152.8)), Some(Scan::ExpectPicker(at(2137.771) + AFTER_REWARDS + LATE)));
        assert_eq!(watch.due(at(2152.9)), None, "once is enough");
        assert_eq!(
            read(&mut watch, start, after),
            [(2152.813, "picker"), (2152.815, "picker"), (2152.879, "picker"), (2162.817, "stop")]
        );
        assert_eq!(watch.due(at(2163.0)), None, "the relic is chosen");
    }

    #[test]
    fn a_player_without_a_relic_gets_the_picker_right_after_the_round() {
        // Captured 2026-12-26.
        let log = "\
2243.356 Sys [Info]: VoidProjections: OpenVoidProjectionRewardScreenRMI
2243.363 Script [Info]: ProjectionsCountdown.lua: Initialize timer true\t5
2248.403 Script [Info]: ThemedProjectionManager.lua: PopulateInventoryGrid
2248.486 Script [Info]: ProjectionsCountdown.lua: Initialize timer nil\t20";
        let (mut watch, start) = (RelicGridWatch::default(), Instant::now());
        let (before, after) = log.split_at(log.find("2248.403").unwrap());
        read(&mut watch, start, before);
        assert!(watch.due(start + Duration::from_secs_f64(2248.4)).is_some());
        assert_eq!(read(&mut watch, start, after), [(2248.403, "picker"), (2248.486, "picker")]);
    }

    #[test]
    fn rewards_coming_in_put_the_picker_off() {
        let (mut watch, t) = (RelicGridWatch::default(), Instant::now());
        assert_eq!(watch.event(&Event::RelicRoundOver, t), None);
        assert!(watch.due(t + 5 * SECOND).is_some());
        assert_eq!(watch.event(&Event::RelicRewardsIn, t + 5 * SECOND), Some(Scan::Stop));
        assert_eq!(watch.due(t + 19 * SECOND), None);
        assert!(watch.due(t + 20 * SECOND).is_some());
    }

    #[test]
    fn a_picker_that_never_came_is_forgotten() {
        let (mut watch, t) = (RelicGridWatch::default(), Instant::now());
        watch.event(&Event::RelicRewardsIn, t);
        let late = t + AFTER_REWARDS + LATE;
        assert_eq!(watch.due(late), None);
        assert_eq!(
            watch.event(&Event::RelicInventoryOpen, late),
            Some(Scan::Until(late + SCAN_FOR, RelicGrid::VoidRelics))
        );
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

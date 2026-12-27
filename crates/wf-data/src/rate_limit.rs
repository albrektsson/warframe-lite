//! Persistent warframe.market request budgets. All timestamps are Unix milliseconds.
use crate::market_queue::{Kind, Mode};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Budget {
    next: u64,
    auction: u64,
    background: u64,
    pub pause: u64,
    pub blocked: bool,
    pub reduced_until: u64,
    pub limited: u64,
    pub requests: u64,
    pub recent: Vec<u64>,
    pub last_status: u16,
    strikes: u32,
    last_limit: u64,
    failures: u32,
}

impl Budget {
    pub fn reward_screen(&mut self, now: u64) {
        self.background = self.background.max(now + 20000);
    }

    pub fn ready(&self, kind: Kind) -> u64 {
        self.next.max(match kind {
            Kind::Auction => self.auction,
            Kind::Background => self.background,
            _ => 0,
        })
    }

    pub fn reserve(&mut self, now: u64, kind: Kind, mode: Mode) {
        self.next = now
            + if mode == Mode::Conservative {
                1000
            } else {
                500
            };
        if kind == Kind::Auction {
            self.auction = now
                + if mode == Mode::Conservative {
                    15000
                } else {
                    7500
                };
        }
        if matches!(kind, Kind::Background | Kind::Reward) {
            self.background = now + if kind == Kind::Reward { 20000 } else { 3000 };
        }
        self.requests += 1;
        self.recent.retain(|&t| now.saturating_sub(t) < 60000);
        self.recent.push(now);
    }

    pub fn record(&mut self, now: u64, status: u16, retry: Option<u64>) {
        self.last_status = status;
        let delay = match status {
            403 => {
                self.blocked = true;
                0
            }
            429 => {
                self.limited += 1;
                if now.saturating_sub(self.last_limit) > 3600000 {
                    self.strikes = 0;
                }
                self.last_limit = now;
                self.strikes = (self.strikes + 1).min(3);
                [0, 300000, 900000, 1800000][self.strikes as usize]
            }
            509 => {
                self.reduced_until = now + 1800000;
                300000
            }
            500..=599 | 0 => {
                self.failures = (self.failures + 1).min(7);
                (5000 << (self.failures - 1)) + fastrand::u64(0..1000)
            }
            200..=299 => {
                self.failures = 0;
                0
            }
            _ => 0,
        };
        self.pause = self
            .pause
            .max(now.saturating_add(delay))
            .max(retry.unwrap_or(0));
    }
}

pub(crate) fn retry_at(value: &str, now: u64) -> Option<u64> {
    if let Ok(secs) = value.trim().parse::<u64>() {
        return Some(now.saturating_add(secs.saturating_mul(1000)));
    }
    let date =
        time::OffsetDateTime::parse(value.trim(), &time::format_description::well_known::Rfc2822)
            .ok()?;
    u64::try_from(date.unix_timestamp()).ok()?.checked_mul(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conservative_mode_halves_both_rates() {
        let mut b = Budget::default();
        b.reserve(0, Kind::Auction, Mode::Conservative);
        assert_eq!(b.ready(Kind::Auction), 15000);
        assert_eq!(b.ready(Kind::Reward), 1000);
        b.reward_screen(3000);
        assert_eq!(b.ready(Kind::Background), 23000);
    }

    #[test]
    fn budgets_overlap_without_bursts() {
        let mut b = Budget::default();
        b.reserve(10, Kind::Auction, Mode::Standard);
        assert_eq!(b.ready(Kind::Browser), 510);
        assert_eq!(b.ready(Kind::Auction), 7510);
        b.reserve(510, Kind::Background, Mode::Standard);
        assert_eq!(b.ready(Kind::Background), 3510);
        b.reserve(1010, Kind::Reward, Mode::Standard);
        assert_eq!(b.ready(Kind::Background), 21010);
        assert_eq!(b.ready(Kind::Auction), 7510);
    }

    #[test]
    fn retry_after_supports_both_forms_and_never_shortens_a_pause() {
        assert_eq!(retry_at("60", 42), Some(60042));
        assert_eq!(
            retry_at("Sun, 06 Nov 1994 08:49:37 GMT", 0),
            Some(784111777000)
        );
        let mut b = Budget::default();
        b.record(1, 429, Some(600001));
        b.record(2, 200, None);
        assert_eq!(b.pause, 600001);
        b.record(600001, 429, None);
        assert_eq!(b.pause, 1500001);
        b.record(1500001, 429, None);
        assert_eq!(b.pause, 3300001);
        b.record(8000000, 429, None);
        assert_eq!(b.pause, 8300000);
    }

    #[test]
    fn protection_survives_success_from_an_inflight_request() {
        let mut b = Budget::default();
        b.record(1, 509, None);
        b.record(2, 403, None);
        b.record(3, 200, None);
        assert!(b.blocked);
        assert_eq!(b.reduced_until, 1800001);
        assert_eq!(b.pause, 300001);
    }

    #[test]
    fn server_failures_back_off_and_recover() {
        let mut b = Budget::default();
        for (status, min) in [(502, 5000), (503, 10000), (0, 20000)] {
            b.record(0, status, None);
            assert!((min..min + 1000).contains(&b.pause));
        }
        b.record(25000, 200, None);
        b.record(26000, 500, None);
        assert!((31000..32000).contains(&b.pause));
    }
}

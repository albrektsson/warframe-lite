//! Listing statistics for the per-copy advisor.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

/// Recency window for the listing filter (§3.1) — a placeholder, not
/// calibrated against real distribution data (spec §3.4's closing note).
pub const RECENCY_WINDOW_DAYS: i64 = 30;
/// Minimum sample for comparable offers and normal confidence.
pub const MIN_LISTINGS: usize = 5;

/// The three fields [`evaluate`] needs off one listing — a slim mirror of
/// [`wf_data::riven_market::RivenAuction`]'s public price fields. Owner
/// status is deliberately absent: per spec §3.1, seller reachability plays
/// no role in Floor/Ceiling (unlike `market.rs`'s Prime Part pricing) — a
/// recency-only filter, so it can't skew toward whichever timezone happens
/// to be awake when the player checks.
#[derive(Debug, Clone, Copy)]
pub struct ListingInput {
    pub is_direct_sell: bool,
    pub buyout_price: Option<u32>,
    pub top_bid: Option<u32>,
    pub updated: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RivenListings {
    #[serde(default)]
    pub history: Vec<(u64, u32)>,
    #[serde(default)]
    pub median: Option<u32>,
    #[serde(default)]
    pub sample: usize,
    #[serde(default)]
    pub rolls: Vec<(u64, u32)>,
    pub floor: Option<u32>,
    pub ceiling: Option<u32>,
    pub ceiling_low_confidence: bool,
}

impl RivenListings {
    pub(crate) fn record(&mut self, previous: Option<wf_data::cache::Stamped<Self>>, now: u64) {
        if let Some(old) = previous {
            self.history = old.value.history;
            if self.history.is_empty() && !old.value.ceiling_low_confidence {
                if let Some(v) = old.value.median {
                    self.history.push((old.fetched_at, v));
                }
            }
        }
        if let Some(v) = self.median.filter(|_| !self.ceiling_low_confidence) {
            self.history.retain(|(t, _)| t / 86400 < now / 86400);
            self.history.push((now, v));
        }
        self.history.drain(..self.history.len().saturating_sub(30));
    }
}

pub fn evaluate(listings: &[ListingInput], now: OffsetDateTime) -> RivenListings {
    let mut prices = price_signals(listings, now);
    prices.sort_by(|a, b| a.partial_cmp(b).expect("prices are never NaN"));

    let floor = percentile(&prices, 10.0);
    let ceiling = percentile(&prices, 90.0);
    let low_confidence = prices.len() < MIN_LISTINGS;

    RivenListings {
        median: percentile(&prices, 50.0).map(|p| p.round() as u32),
        sample: prices.len(),
        rolls: Vec::new(),
        history: Vec::new(),
        floor: floor.map(|f| f.round() as u32),
        ceiling: ceiling.map(|c| c.round() as u32),
        ceiling_low_confidence: low_confidence,
    }
}

/// §3.1 recency filter + §3.2 price extraction, combined: every listing
/// `updated` within [`RECENCY_WINDOW_DAYS`] of `now`, reduced to its one
/// price signal (buyout for a direct sell; `top_bid` for a bidding auction,
/// *only* if a bid exists — a bidding listing with no bid yet carries no
/// price signal and is dropped, not counted as zero).
fn price_signals(listings: &[ListingInput], now: OffsetDateTime) -> Vec<f64> {
    listings
        .iter()
        .filter(|l| is_recent(l, now))
        .filter_map(price_of)
        .map(|p| p as f64)
        .collect()
}

pub(crate) fn is_recent(listing: &ListingInput, now: OffsetDateTime) -> bool {
    match listing.updated {
        // No timestamp at all is treated as stale (conservative — this
        // filter's whole purpose is trusting only listings with a known,
        // recent `updated`).
        None => false,
        Some(updated) => now - updated <= Duration::days(RECENCY_WINDOW_DAYS),
    }
}

pub(crate) fn price_of(listing: &ListingInput) -> Option<u32> {
    if listing.is_direct_sell {
        listing.buyout_price
    } else {
        listing.top_bid
    }
}

/// `p`th percentile (0-100) of an already-sorted, non-empty-or-empty slice,
/// via standard linear interpolation between ranks (NumPy-default style) —
/// so a small sample doesn't collapse to exactly `min()`/`max()`. `None` for
/// an empty slice (nothing to compute a percentile of).
fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    match sorted.len() {
        0 => None,
        1 => Some(sorted[0]),
        n => {
            let rank = (p / 100.0) * (n - 1) as f64;
            let lower = rank.floor() as usize;
            let upper = rank.ceil() as usize;
            if lower == upper {
                Some(sorted[lower])
            } else {
                let frac = rank - lower as f64;
                Some(sorted[lower] + (sorted[upper] - sorted[lower]) * frac)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap()
    }

    fn direct_sell(price: u32, days_ago: i64) -> ListingInput {
        ListingInput {
            is_direct_sell: true,
            buyout_price: Some(price),
            top_bid: None,
            updated: Some(now() - Duration::days(days_ago)),
        }
    }

    fn bidding(top_bid: Option<u32>, days_ago: i64) -> ListingInput {
        ListingInput {
            is_direct_sell: false,
            buyout_price: None,
            top_bid,
            updated: Some(now() - Duration::days(days_ago)),
        }
    }

    #[test]
    fn no_listings_at_all_is_insufficient_data_with_no_floor_or_ceiling() {
        let result = evaluate(&[], now());
        assert_eq!(result.floor, None);
        assert_eq!(result.ceiling, None);
        assert_eq!(result.median, None);
        assert!(result.ceiling_low_confidence);
    }

    #[test]
    fn below_min_listings_abstains_even_though_floor_and_ceiling_still_compute() {
        let listings: Vec<_> = (0..4).map(|_| direct_sell(100, 1)).collect();
        let result = evaluate(&listings, now());
        assert_eq!(result.sample, 4);
        assert_eq!(result.floor, Some(100));
        assert!(result.ceiling_low_confidence);
    }

    #[test]
    fn exactly_min_listings_no_longer_abstains() {
        let listings: Vec<_> = (0..MIN_LISTINGS).map(|_| direct_sell(100, 1)).collect();
        let result = evaluate(&listings, now());
        assert_eq!(result.sample, MIN_LISTINGS);
        assert!(!result.ceiling_low_confidence);
    }

    #[test]
    fn mixed_prices_retain_median_and_sample() {
        let listings = [10, 10, 200, 450, 17000].map(|p| direct_sell(p, 1));
        let result = evaluate(&listings, now());
        assert_eq!(result.median, Some(200));
        assert_eq!(result.sample, 5);
        assert_eq!(result.floor, Some(10));
    }

    #[test]
    fn a_bidding_listing_with_no_bid_yet_contributes_no_price_signal() {
        let listings = vec![
            bidding(None, 1),
            bidding(None, 1),
            direct_sell(50, 1),
            direct_sell(50, 1),
            direct_sell(50, 1),
        ];
        let result = evaluate(&listings, now());
        // Only the 3 direct-sell listings count toward MIN_LISTINGS, so this
        // still abstains despite 5 raw listings being present.
        assert!(result.ceiling_low_confidence);
    }

    #[test]
    fn a_bidding_listing_with_a_bid_uses_the_top_bid_as_its_price() {
        let listings = vec![bidding(Some(200), 1)];
        let result = evaluate(&listings, now());
        assert_eq!(result.floor, Some(200));
        assert_eq!(result.ceiling, Some(200));
    }

    #[test]
    fn listings_older_than_the_recency_window_are_dropped() {
        let listings: Vec<_> = (0..MIN_LISTINGS)
            .map(|_| direct_sell(100, RECENCY_WINDOW_DAYS + 1))
            .collect();
        let result = evaluate(&listings, now());
        assert_eq!(result.floor, None);
        assert!(result.ceiling_low_confidence);
    }

    #[test]
    fn a_listing_exactly_at_the_recency_boundary_still_counts() {
        let listings: Vec<_> = (0..MIN_LISTINGS)
            .map(|_| direct_sell(100, RECENCY_WINDOW_DAYS))
            .collect();
        let result = evaluate(&listings, now());
        assert_eq!(result.floor, Some(100));
    }

    #[test]
    fn a_listing_with_no_updated_timestamp_is_dropped() {
        let listings = vec![ListingInput {
            is_direct_sell: true,
            buyout_price: Some(100),
            top_bid: None,
            updated: None,
        }];
        let result = evaluate(&listings, now());
        assert_eq!(result.floor, None);
    }

    #[test]
    fn owner_reachability_plays_no_role_only_listing_input_has_no_status_field() {
        // Compile-time proof, effectively: ListingInput has no owner/status
        // field at all for `evaluate` to filter on (see the module doc).
        let listings = vec![direct_sell(100, 1)];
        let _ = evaluate(&listings, now());
    }

    #[test]
    fn a_single_joke_listing_outlier_does_not_dominate_ceiling_with_enough_real_depth() {
        // Mirrors the live dual_toxocyst finding (research doc §5): a dense
        // low cluster plus one wildly-priced outlier. The 90th percentile
        // should sit far below the outlier, not near it.
        let mut listings: Vec<ListingInput> = (0..20).map(|_| direct_sell(50, 1)).collect();
        listings.push(direct_sell(888_888, 1));
        let result = evaluate(&listings, now());
        let ceiling = result.ceiling.expect("ceiling computed");
        assert!(
            ceiling < 200,
            "ceiling {ceiling} should not be dragged toward the 888888 outlier"
        );
    }

    #[test]
    fn percentile_of_a_single_value_is_that_value() {
        assert_eq!(percentile(&[42.0], 10.0), Some(42.0));
        assert_eq!(percentile(&[42.0], 90.0), Some(42.0));
    }

    #[test]
    fn percentile_interpolates_linearly_between_ranks() {
        // NumPy-default linear interpolation, worked example: [10, 20, 30, 40],
        // 50th percentile: rank = 0.5 * 3 = 1.5 -> interpolate between index
        // 1 (20) and index 2 (30) at frac 0.5 -> 25.
        let sorted = vec![10.0, 20.0, 30.0, 40.0];
        assert_eq!(percentile(&sorted, 50.0), Some(25.0));
    }

    #[test]
    fn percentile_of_empty_is_none() {
        assert_eq!(percentile(&[], 50.0), None);
    }

    #[test]
    fn history_keeps_last_good_snapshot_per_day_and_bounds_size() {
        use wf_data::cache::Stamped;
        let mut previous = None;
        for day in 1..=32 {
            for price in [10, 20] {
                let fetched_at = day * 86400 + u64::from(price);
                let mut value = evaluate(&[direct_sell(price, 1); 5], now());
                value.record(previous, fetched_at);
                previous = Some(Stamped { value, fetched_at });
            }
        }
        let mut thin = evaluate(&[direct_sell(5, 1)], now());
        thin.record(previous, 33 * 86400);
        assert_eq!(thin.history.len(), 30);
        assert_eq!(thin.history[0], (3 * 86400 + 20, 20));
        assert_eq!(thin.history[29], (32 * 86400 + 20, 20));
    }
}

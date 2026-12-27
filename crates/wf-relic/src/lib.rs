//! Relic reward evaluation: turn OCR'd reward names into a ranked, priced list
//! so the overlay can highlight the most valuable pick.

pub mod bom;
pub mod index;
pub mod inventory;
pub mod mastery;
pub mod owned;
pub mod owned_parts;
pub mod owned_rivens;
pub mod part_market;
pub mod part_quantities;
pub mod prime_part;
pub mod regions;
pub mod relic_names;
pub mod relics;
pub mod riven_advisor;
pub mod riven_build;
pub mod riven_bulk_stats;
pub mod riven_catalogue;
pub mod riven_decode;
pub mod riven_pricing;
pub mod riven_weapon_slugs;
pub mod run_pick;
mod wfcd;
pub mod wishlist;

pub use bom::{bom_plans, BomGap, BomPlan};
pub use index::ItemIndex;
pub use mastery::MasterySet;
pub use owned::{
    apply_confirmed_count, count_source, intact_age,
    intact_age_range, mark_seen, owned_counts, owned_evidence, parse_refinement,
    OwnedCount, OwnedEntry, OwnedRelics, RelicEvidence, Refinement, Source, STALE_AFTER,
};
pub use inventory::OwnedInventory;
pub use owned_parts::{OwnedParts, OwnedPrimeParts};
pub use owned_rivens::OwnedRivens;
pub use part_market::{resolve as part_market_info, PartMarketInfo};
pub use part_quantities::{EquipmentCategory, PartQuantities, CATEGORY_ORDER};
pub use prime_part::{inventory_prime_part, prime_part, reward_label, PrimePart};
pub use regions::{
    InventoryGridRegions, InventorySlot, Rect, RelicGridRegions, RelicSlot, RewardRegions,
};
pub use relic_names::{RelicIdentity, RelicNameIndex};
pub use relics::{
    active_tier_reward_names, mastery_browser, mastery_plan, rank as rank_relics, tier_of,
    vaulted_rewards, MasteryEntry, PrimePartGroup, PrimePlan, PrimeRelicSource,
    RelicContext, RelicIndex, RelicInfo, RelicPick, RelicReward,
};
pub use riven_bulk_stats::RivenBulkStats;
pub use riven_catalogue::{RivenCatalogue, RivenModCategory, WeaponRivenInfo};
pub use riven_decode::{decode as decode_riven, DecodedRiven, DecodedStat, RawRiven as RivenRawRiven, RawStat as RivenRawStat};
pub use riven_pricing::{
    evaluate as evaluate_riven_price, ListingInput, RivenListings,
    MIN_LISTINGS as RIVEN_MIN_LISTINGS,
};
pub use run_pick::{
    has_valuable_rare, is_rare_drop, needed_parts, picks_in_view, pinned_primes, run_picks, Goal, PicksInView, RunPick,
    RunWish, Squad,
};
pub use wishlist::Wishlist;

use std::collections::HashMap;
use wf_data::market_queue::{self, Kind, Permit};
use std::time::Duration;

use wf_data::market::{MarketClient, PriceSummary};
use wf_data::riven_market::RivenMarketClient;

/// A disk-backed cache of per-item price summaries.
pub type PriceCache = wf_data::cache::KeyedCache<PriceSummary>;

/// Load the shared on-disk price cache every price lookup (relic or reward)
/// reads from and writes back to.
pub fn price_cache(platform: &str) -> PriceCache {
    PriceCache::load(&market_file(platform, "prices-v2.json"))
}

fn market_file(platform: &str, file: &str) -> String {
    if platform.bytes().all(|b| b.is_ascii_alphanumeric()) {
        format!("{platform}-{file}")
    } else {
        format!("custom-{:02x?}-{file}", platform.as_bytes())
    }
}

/// A disk-backed cache of per-Riven-type listing statistics,
/// keyed by `weapon_url_name` (the warframe.market riven-weapon slug — see
/// [`wf_data::riven_market`]). Never shares storage with [`OwnedRivens`]'s
/// `rivens.json`: identity/decoded-stat data persists across sessions, but
/// price/Verdict data is explicitly live-only (spec §6) — this cache exists
/// purely for the stale-serves-instantly pattern, not as a source of truth.
pub type RivenPriceCache = wf_data::cache::KeyedCache<RivenListings>;

/// Load the shared on-disk riven-price cache.
pub fn riven_price_cache(platform: &str) -> RivenPriceCache {
    RivenPriceCache::load(&market_file(platform, "riven-prices.json"))
}

/// Game catalogues are downloaded at most this often: they only change with a
/// game update. Every `load_cached` here uses it.
pub(crate) const CATALOGUE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

/// Tuning for cached price lookups.
#[derive(Debug, Clone, Copy)]
pub struct PriceOpts {
    /// Cached prices younger than this are used without any network call.
    pub fresh_ttl: Duration,
    /// Per-request timeout when a live fetch is needed. On timeout/error a stale
    /// cached value is served if available — vital for the short relic-selection
    /// window.
    pub fetch_timeout: Duration,
}

impl PriceOpts {
    pub fn relic() -> Self {
        Self { fresh_ttl: SIX_HOURS, ..Self::default() }
    }
}

impl Default for PriceOpts {
    fn default() -> Self {
        Self {
            fresh_ttl: Duration::from_secs(30 * 60),
            fetch_timeout: Duration::from_millis(2500),
        }
    }
}

/// One evaluated reward choice from the fissure screen.
#[derive(Debug, Clone)]
pub struct RewardEval {
    /// Raw OCR text for this choice.
    pub ocr: String,
    /// Matched catalogue name, if resolved.
    pub matched_name: Option<String>,
    /// Matched market slug, if resolved.
    pub slug: Option<String>,
    /// Match confidence (1.0 = exact).
    pub score: f32,
    /// Ducat value, if a prime part.
    pub ducats: Option<u32>,
    /// Lowest active sell price in platinum, if resolved.
    pub plat: Option<u32>,
    /// Whether every relic that can drop this reward is itself vaulted (see
    /// [`vaulted_rewards`]).
    pub vaulted: bool,
}

impl RewardEval {
    fn unresolved(ocr: String) -> Self {
        Self {
            ocr,
            matched_name: None,
            slug: None,
            score: 0.0,
            ducats: None,
            plat: None,
            vaulted: false,
        }
    }

    /// A recognized-but-untradable reward (Forma, Kuva, Endo, …): labelled, but
    /// with no market price.
    fn untradable(ocr: String, label: &str) -> Self {
        Self {
            ocr,
            matched_name: Some(label.to_string()),
            slug: None,
            score: 1.0,
            ducats: None,
            plat: None,
            vaulted: false,
        }
    }
}

/// Recognize common relic rewards that are not tradable on warframe.market, so
/// they are labelled instead of fuzzy-matched to a similar tradable item.
fn untradable_label(name: &str) -> Option<&'static str> {
    let n = index::normalize(name);
    // Substring checks tolerate OCR prefixes/suffixes and quantity markers.
    const TABLE: &[(&str, &str)] = &[
        ("forma", "Forma (untradable)"),
        ("kuva", "Kuva (untradable)"),
        ("endo", "Endo (untradable)"),
        ("exilus", "Exilus Adapter (untradable)"),
    ];
    TABLE
        .iter()
        .find(|(needle, _)| n.contains(needle))
        .map(|(_, label)| *label)
}

/// Evaluate the reward choices in screen order: resolve each name to an item and
/// look up its platinum price and ducat value. Order is preserved so the caller
/// can map results back to on-screen positions.
///
/// Prices come through a disk-backed [`PriceCache`]:
/// fresh cached prices are used instantly, stale/missing ones are fetched
/// concurrently with a short timeout, and on timeout/error a stale value is
/// served — so the panel is ready within the few-second selection window even
/// when warframe.market is slow.
pub async fn evaluate_cached(
    names: &[String],
    index: &ItemIndex,
    market: &MarketClient,
    cache: &PriceCache,
    opts: PriceOpts,
    vaulted: &HashMap<String, bool>,
) -> Vec<RewardEval> {
    let resolutions: Vec<Resolution> = names.iter().map(|n| resolve(n, index)).collect();

    // Price all matched items concurrently.
    let price_futs = resolutions.iter().map(|r| async move {
        match r {
            Resolution::Matched { slug, .. } => cached_price(cache, market, slug, opts).await.0,
            _ => None,
        }
    });
    let prices = futures::future::join_all(price_futs).await;

    let evals: Vec<RewardEval> = names
        .iter()
        .zip(resolutions)
        .zip(prices)
        .map(|((ocr, res), price)| build_eval(ocr.clone(), res, price, vaulted))
        .collect();

    evals
}

/// Like [`evaluate_cached`], but with whatever prices are in `cache`, however
/// old, so there is nothing to wait for.
pub fn evaluate_known(
    names: &[String],
    index: &ItemIndex,
    cache: &PriceCache,
    vaulted: &HashMap<String, bool>,
) -> Vec<RewardEval> {
    names.iter().map(|name| evaluate_known_reward(name, index, cache, vaulted)).collect()
}

/// Resolve one card with its last known price, without waiting for a refresh.
pub fn evaluate_known_reward(
    name: &str,
    index: &ItemIndex,
    cache: &PriceCache,
    vaulted: &HashMap<String, bool>,
) -> RewardEval {
    let resolution = resolve(name, index);
    let price = match &resolution {
        Resolution::Matched { slug, .. } => cache.get(slug).map(|price| price.value),
        _ => None,
    };
    build_eval(name.to_string(), resolution, price, vaulted)
}

/// From the OCR of the candidate slots, pick the ones that are real rewards.
///
/// Each slot text is fuzzy-matched; slots that resolve are kept in left-to-right
/// order. Because candidate centres are spaced at half-pitch, a real card can be
/// partially caught by an adjacent slot too — so when two *adjacent* slots both
/// resolve, only the higher-scoring one is kept. The returned OCR strings can be
/// passed to [`evaluate_cached`].
pub fn select_rewards(slot_texts: &[String], index: &ItemIndex) -> Vec<String> {
    let scored: Vec<Option<f32>> = slot_texts
        .iter()
        .map(|t| {
            // Forma/Kuva/Endo/Exilus are real rewards but aren't in the tradable
            // catalogue — recognize them so a mostly-Forma screen still resolves
            // ≥2 slots and triggers.
            if untradable_label(t).is_some() {
                return Some(0.9);
            }
            // A fissure reward is always a Prime part; reject anything else
            // (mods, arcanes, relics, …) so the Void Relics inventory grid, an
            // end-of-mission loot summary, or other on-screen text can't be
            // mistaken for a reward screen.
            index.best_match(t).filter(|m| is_prime(m.item)).map(|m| m.score)
        })
        .collect();

    let mut kept: Vec<usize> = Vec::new();
    for i in 0..slot_texts.len() {
        if scored[i].is_none() {
            continue;
        }
        if let Some(&last) = kept.last() {
            if i == last + 1 {
                // Adjacent conflict: keep the better score, drop the other.
                if scored[i] > scored[last] {
                    kept.pop();
                    kept.push(i);
                }
                continue;
            }
        }
        kept.push(i);
    }
    kept.into_iter().map(|i| slot_texts[i].clone()).collect()
}

/// How a reward name resolved against the catalogue.
enum Resolution {
    Untradable(&'static str),
    Matched {
        name: String,
        slug: String,
        score: f32,
        ducats: Option<u32>,
    },
    Unresolved,
}

/// Whether a catalogue item is tagged `prime` — a fissure reward is always
/// either a Prime part/blueprint or one of the untradables handled separately
/// by [`untradable_label`], so this is the only shape a resolved reward can
/// take. Rejects everything else (mods, arcanes, relics, …) that might
/// otherwise clear the fuzzy-match threshold on noisy OCR text — including
/// "Primed"-named mods, since the check is on the catalogue tag, not the name.
fn is_prime(item: &wf_data::items::Item) -> bool {
    item.tags.iter().any(|t| t == "prime")
}

fn resolve(name: &str, index: &ItemIndex) -> Resolution {
    if let Some(label) = untradable_label(name) {
        return Resolution::Untradable(label);
    }
    match index.best_match(name) {
        Some(m) if is_prime(m.item) => Resolution::Matched {
            name: m.item.name.clone(),
            slug: m.item.slug.clone(),
            score: m.score,
            ducats: m.item.ducats,
        },
        _ => Resolution::Unresolved,
    }
}

fn build_eval(
    ocr: String,
    res: Resolution,
    price: Option<PriceSummary>,
    vaulted: &HashMap<String, bool>,
) -> RewardEval {
    match res {
        Resolution::Untradable(label) => RewardEval::untradable(ocr, label),
        Resolution::Unresolved => RewardEval::unresolved(ocr),
        Resolution::Matched {
            name,
            slug,
            score,
            ducats,
        } => RewardEval {
            vaulted: vaulted.get(&name).copied().unwrap_or(false),
            ocr,
            matched_name: Some(name),
            slug: Some(slug),
            score,
            ducats,
            plat: price.and_then(|p| p.lowest_sell),
        },
    }
}

/// Whether a cached lookup's value came from a fresh cache hit or a live
/// fetch that just succeeded ([`Ok`]), or from a live fetch that failed —
/// timeout, network error, or a non-2xx like a warframe.market 429 —
/// falling back to any stale cached value it could find ([`Failed`]).
/// [`Ok`]: FetchStatus::Ok
/// [`Failed`]: FetchStatus::Failed
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchStatus {
    Ok,
    Failed,
}

/// Resolve `key` via its cache: fresh → instant; stale/missing → run `fetch`
/// under a timeout, falling back to any stale value if it fails.
async fn cached_or_fetch<V>(
    cache: &wf_data::cache::KeyedCache<V>,
    key: &str,
    kind: Kind,
    opts: PriceOpts,
    ttl: impl Fn(&V) -> Duration,
    fetch: impl AsyncFnOnce(&Permit) -> anyhow::Result<V>,
) -> (Option<V>, FetchStatus)
where
    V: serde::Serialize + serde::de::DeserializeOwned + Clone,
{
    let fresh = || cache.get(key).is_some_and(|c| c.age() < ttl(&c.value));
    if fresh() {
        market_queue::hit();
        return (cache.get(key).map(|c| c.value), FetchStatus::Ok);
    }
    let lookup = async {
        let permit = market_queue::acquire(kind, key, || {
            cache.refresh();
            fresh()
        }).await?;
        if let Some(permit) = permit {
            let value = fetch(&permit).await?;
            cache.put(key, value);
            cache.save();
        }
        Ok::<_, anyhow::Error>(())
    };
    let status = match tokio::time::timeout(opts.fetch_timeout, lookup).await {
        Ok(Ok(())) => FetchStatus::Ok,
        result => {
            tracing::debug!("market lookup for {key} failed: {result:?}");
            cache.refresh();
            FetchStatus::Failed
        }
    };
    (cache.get(key).map(|c| c.value), status)
}

pub const SIX_HOURS: Duration = Duration::from_secs(6 * 3600);
pub const BROWSE_TTL: Duration = Duration::from_secs(2 * 3600);

pub fn price_ttl(price: &PriceSummary, base: Duration) -> Duration {
    if price.lowest_sell.is_none() && price.highest_buy.is_none() {
        base.max(SIX_HOURS)
    } else {
        base
    }
}

pub async fn cached_price(
    cache: &PriceCache,
    market: &MarketClient,
    slug: &str,
    opts: PriceOpts,
) -> (Option<PriceSummary>, FetchStatus) {
    cached_or_fetch(cache, slug, market.kind, opts, |p| price_ttl(p, opts.fresh_ttl),
        async |permit| market.price_summary(slug, permit).await).await
}

/// Caps how many lookups [`prewarm_reward_prices`] fires at once. Unlike
/// [`evaluate_cached`]'s handful of on-screen rewards (fine to fetch
/// unbounded), a tier's worth of owned relics can be dozens of distinct
/// reward items — an unbounded burst against warframe.market would be
/// inconsiderate, so this bounds it the same way the `wf-browse` GUI already
/// bounds its own bulk price warm-up.
const PREWARM_CONCURRENCY: usize = 8;

/// Warm the price cache for `names` (reward item names, e.g. "Mirage Prime
/// Blueprint" — not slugs) without needing a reward screen's OCR'd slot list:
/// resolves each to its catalogue slug and fetches/caches its price the same
/// way [`evaluate_cached`] does, at bounded concurrency (see
/// [`PREWARM_CONCURRENCY`]). Used to pre-warm prices as soon as a fissure
/// starts (see [`relics::active_tier_reward_names`]) rather than only once
/// the reward screen actually appears, so a fresh price is more likely to
/// already be on disk inside the short selection window.
pub async fn prewarm_reward_prices(
    names: &[String],
    index: &ItemIndex,
    market: &MarketClient,
    cache: &PriceCache,
    opts: PriceOpts,
) {
    let mut slugs: Vec<String> = names
        .iter()
        .filter_map(|n| index.best_match(n).filter(|m| is_prime(m.item)).map(|m| m.item.slug.clone()))
        .collect();
    cache.refresh();
    slugs.sort_unstable();
    slugs.dedup();
    slugs.retain(|slug| cache.get(slug).is_none_or(|c| c.age() >= opts.fresh_ttl));
    slugs.sort_by_key(|slug| cache.get(slug).map(|c| c.fetched_at));
    slugs.truncate(12);
    warm_prices(&slugs, market, cache, opts).await;
}

/// Bring the cached prices of `slugs` up to date, at the same bounded
/// concurrency (see [`PREWARM_CONCURRENCY`]).
pub async fn warm_prices(slugs: &[String], market: &MarketClient, cache: &PriceCache, opts: PriceOpts) {
    use futures::stream::StreamExt;

    futures::stream::iter(slugs)
        .for_each_concurrent(if market.kind == Kind::Background { 1 } else { PREWARM_CONCURRENCY }, |slug| async move {
            cached_price(cache, market, slug, opts).await;
        })
        .await;
}

/// Lowest sell price (platinum) for `slug` via the disk price cache: fresh →
/// instant, stale/missing → bounded fetch falling back to stale. Used to price
/// relics for the owned-relic guide.
pub async fn cached_plat(
    cache: &PriceCache,
    market: &MarketClient,
    slug: &str,
    opts: PriceOpts,
) -> Option<u32> {
    cached_plat_status(cache, market, slug, opts).await.0
}

/// Like [`cached_plat`], but also reports [`FetchStatus`] — whether the
/// result came from a fresh cache hit / successful live fetch, or a failed
/// one falling back to a stale value. Used by wf-browse's lazy price map
/// (ADR-0012, issue #100) to back off its retry cadence on repeated
/// failures instead of a confirmed empty market.
pub async fn cached_plat_status(
    cache: &PriceCache,
    market: &MarketClient,
    slug: &str,
    opts: PriceOpts,
) -> (Option<u32>, FetchStatus) {
    let (price, status) = cached_price(cache, market, slug, opts).await;
    (price.and_then(|s| s.lowest_sell), status)
}

/// [`RivenListings`] for `weapon_url_name` via the disk riven-price cache,
/// with the same fallback rules as Prime Part prices.
pub async fn cached_riven_verdict_status(
    cache: &RivenPriceCache,
    market: &RivenMarketClient,
    weapon_url_name: &str,
    opts: PriceOpts,
) -> (Option<RivenListings>, FetchStatus) {
    cached_or_fetch(cache, weapon_url_name, Kind::Auction, opts, |_| SIX_HOURS, async |permit| {
        let auctions = market.auctions_for(weapon_url_name, permit).await?;
        let listings: Vec<ListingInput> = auctions.iter()
            .map(|a| ListingInput {
                is_direct_sell: a.is_direct_sell,
                buyout_price: a.buyout_price,
                top_bid: a.top_bid,
                updated: a.updated,
            })
            .collect();
        let now = time::OffsetDateTime::now_utc();
        let mut result = evaluate_riven_price(&listings, now);
        result.record(cache.get(weapon_url_name), wf_data::cache::now_unix());
        result.rolls = listings.iter().zip(&auctions).filter_map(|(listing, auction)| {
            if !listing.is_direct_sell || !riven_pricing::is_recent(listing, now) { return None; }
            let signature = riven_advisor::auction_signature(auction)?;
            Some((signature, riven_pricing::price_of(listing)?))
        }).collect();
        Ok(result)
    })
    .await
}

/// Index of the highest-platinum reward, if any have a price.
pub fn best_by_plat(evals: &[RewardEval]) -> Option<usize> {
    evals
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.plat.map(|p| (i, p)))
        .max_by_key(|&(_, p)| p)
        .map(|(i, _)| i)
}

/// Prefer an unmastered reward within the configured price threshold.
pub fn best_pick(evals: &[RewardEval], mastery: &MasterySet) -> Option<usize> {
    best_pick_with(evals, mastery, wf_data::config::Recommendations::active())
}

fn best_pick_with(
    evals: &[RewardEval],
    mastery: &MasterySet,
    prefs: wf_data::config::Recommendations,
) -> Option<usize> {
    let top = best_by_plat(evals)?;
    if prefs.platinum_first {
        return Some(top);
    }
    let top_plat = u64::from(evals[top].plat?);

    let unmastered_best = evals
        .iter()
        .enumerate()
        .filter(|(_, e)| e.plat.is_some())
        .filter(|(_, e)| e.matched_name.as_deref().is_some_and(|n| !mastery.is_mastered(n)))
        .max_by_key(|(_, e)| e.plat);

    match unmastered_best {
        Some((i, e)) if u64::from(e.plat.unwrap()) * 100 >= top_plat * u64::from(prefs.mastery_percent) => Some(i),
        _ => Some(top),
    }
}

/// Index of the highest-ducat reward, if any are prime parts.
pub fn best_by_ducats(evals: &[RewardEval]) -> Option<usize> {
    evals
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.ducats.map(|d| (i, d)))
        .max_by_key(|&(_, d)| d)
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_data::items::Item;

    fn item(name: &str, tags: &[&str]) -> Item {
        Item {
            slug: index::normalize(name),
            name: name.to_string(),
            ducats: None,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            vaulted: false,
        }
    }

    #[test]
    fn select_rewards_counts_forma_and_rejects_relics() {
        let idx = ItemIndex::new(vec![
            item("Mirage Prime Blueprint", &["prime"]),
            item("Meso N11 Relic", &["relic"]),
        ]);
        // A relic name must never resolve as a fissure reward.
        assert!(select_rewards(&["Meso N11 Relic".to_string()], &idx).is_empty());
        // Forma (untradable) counts toward the ≥2 guard alongside a prime part,
        // so a mostly-Forma screen still triggers. (An empty slot between them, so
        // the adjacent-slot dedup doesn't merge the two cards.)
        let sel = select_rewards(
            &[
                "Forma Blueprint".to_string(),
                String::new(),
                "Mirage Prime Blueprint".to_string(),
            ],
            &idx,
        );
        assert_eq!(sel.len(), 2);
    }

    #[test]
    fn select_rewards_rejects_mods() {
        // A mod (e.g. picked up during the mission, not a fissure reward) must
        // never resolve as a reward choice, even though it isn't relic-tagged
        // and clears the fuzzy-match threshold cleanly.
        let idx = ItemIndex::new(vec![
            item("Mirage Prime Blueprint", &["prime"]),
            item("Blunderbuss", &["mod", "shotgun", "primary"]),
            item("Flame Repellent", &["mod", "warframe"]),
        ]);
        assert!(select_rewards(&["Blunderbuss".to_string()], &idx).is_empty());
        assert!(select_rewards(&["Flame Repellent".to_string()], &idx).is_empty());
        let sel = select_rewards(
            &["Blunderbuss".to_string(), "Mirage Prime Blueprint".to_string()],
            &idx,
        );
        assert_eq!(sel, vec!["Mirage Prime Blueprint".to_string()]);
    }

    fn eval(plat: Option<u32>, ducats: Option<u32>) -> RewardEval {
        RewardEval {
            ocr: String::new(),
            matched_name: None,
            slug: None,
            score: 1.0,
            ducats,
            plat,
            vaulted: false,
        }
    }

    #[test]
    fn ranks_by_plat_and_ducats() {
        let evals = vec![
            eval(Some(12), Some(15)),
            eval(Some(45), Some(45)),
            eval(None, Some(100)),
        ];
        assert_eq!(best_by_plat(&evals), Some(1));
        assert_eq!(best_by_ducats(&evals), Some(2));
    }

    #[test]
    fn handles_all_unresolved() {
        let evals = vec![eval(None, None), eval(None, None)];
        assert_eq!(best_by_plat(&evals), None);
        assert_eq!(best_by_ducats(&evals), None);
    }

    fn matched_eval(name: &str, plat: Option<u32>) -> RewardEval {
        RewardEval {
            ocr: name.to_string(),
            matched_name: Some(name.to_string()),
            slug: None,
            score: 1.0,
            ducats: None,
            plat,
            vaulted: false,
        }
    }

    #[test]
    fn empty_markets_have_a_six_hour_minimum_even_for_rewards() {
        let mut price = PriceSummary::default();
        let reward = PriceOpts::default().fresh_ttl;
        assert_eq!(price_ttl(&price, reward), SIX_HOURS);
        assert_eq!(price_ttl(&price, SIX_HOURS * 2), SIX_HOURS * 2);
        price.highest_buy = Some(10);
        assert_eq!(price_ttl(&price, reward), reward);
        assert_eq!(price_ttl(&price, BROWSE_TTL), BROWSE_TTL);
    }

    #[test]
    fn market_files_isolate_platforms_and_stay_in_the_cache_directory() {
        assert_ne!(market_file("pc", "items.json"), market_file("switch", "items.json"));
        assert_eq!(std::path::Path::new(&market_file("../bad", "items.json")).components().count(), 1);
    }

    #[test]
    fn best_pick_prefers_a_close_unmastered_reward_over_a_pricier_mastered_one() {
        let mastery = MasterySet::of_primes_for_test(&["Ember Prime"]);
        let evals = vec![
            matched_eval("Ember Prime Blueprint", Some(100)), // mastered, top plat
            matched_eval("Nova Prime Blueprint", Some(85)),   // unmastered, within 20%
        ];
        assert_eq!(best_pick(&evals, &mastery), Some(1));
        assert_eq!(best_pick_with(&evals, &mastery, wf_data::config::Recommendations::platinum()), Some(0));
    }

    #[test]
    fn best_pick_falls_back_to_plat_when_the_unmastered_gap_is_too_wide() {
        let mastery = MasterySet::of_primes_for_test(&["Ember Prime"]);
        let evals = vec![
            matched_eval("Ember Prime Blueprint", Some(100)),
            matched_eval("Nova Prime Blueprint", Some(50)), // too far below the top pick
        ];
        assert_eq!(best_pick(&evals, &mastery), Some(0));
        assert_eq!(best_pick_with(&evals, &mastery, wf_data::config::Recommendations::mastery()), Some(1));
    }

    #[test]
    fn best_pick_matches_plat_when_the_top_pick_is_already_unmastered() {
        let mastery = MasterySet::of_primes_for_test(&[]);
        let evals = vec![matched_eval("Ember Prime Blueprint", Some(100)), matched_eval("Nova Prime Blueprint", Some(50))];
        assert_eq!(best_pick(&evals, &mastery), Some(0));
    }
}

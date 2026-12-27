use super::ocr_slots;
use super::reward_watch::{price_rewards, settle_rewards, PriceUpdate};
use crate::catalogues::LiveMastery;
use crate::relics::reward_rows;
use crate::screen::SharedScreen;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use wf_data::market::MarketClient;

/// Reads the reward screen and turns what it says into overlay rows.
pub(super) struct RewardScanner {
    pub(super) ocr: Arc<wf_ocr::Ocr>,
    pub(super) regions: wf_relic::RewardRegions,
    pub(super) index: Arc<wf_relic::ItemIndex>,
    pub(super) market: MarketClient,
    pub(super) cache: Arc<wf_relic::PriceCache>,
    pub(super) mastery: LiveMastery,
    pub(super) vaulted: HashMap<String, bool>,
}

impl RewardScanner {
    /// The reward names on screen right now, or `None` if it can't be captured.
    pub(super) async fn read(&self) -> Option<Vec<String>> {
        let (ocr, regions, index) = (self.ocr.clone(), self.regions.clone(), self.index.clone());
        match tokio::task::spawn_blocking(move || capture_rewards(&ocr, &regions, &index)).await {
            Ok(Ok(names)) => Some(names),
            Ok(Err(e)) => {
                tracing::warn!("reward capture failed: {e:#}");
                None
            }
            Err(e) => {
                tracing::warn!("scan task join error: {e}");
                None
            }
        }
    }

    pub(super) async fn present(
        &self,
        names: Vec<String>,
        seen: std::time::Instant,
        screen: SharedScreen,
    ) {
        let owned = wf_relic::OwnedInventory::open().parts();
        let wishlist = wf_relic::wishlist::load();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let settle = settle_rewards(
            names,
            || self.read(),
            move |names| {
                let _ = tx.send(names);
            },
        );
        let mut best = None;
        let mut first_ms = None;
        let mut cards = Vec::new();
        let price = price_rewards(
            rx,
            |name| wf_relic::evaluate_known_reward(name, &self.index, &self.cache, &self.vaulted),
            |slug| self.price_request(slug),
            |evals| {
                let rows = reward_rows(evals, &self.mastery.borrow(), &owned, &wishlist);
                first_ms.get_or_insert_with(|| seen.elapsed().as_millis() as u64);
                cards = rows
                    .iter()
                    .map(|row| (row.name.clone(), row.plat))
                    .collect();
                best = rows
                    .iter()
                    .find(|row| row.best_pick)
                    .map(|row| row.name.clone());
                screen.show_reward(seen, rows);
            },
        );
        let ((), changed) = tokio::join!(settle, price);
        if let Some(first_ms) = first_ms {
            let observation = wf_data::session::Observation {
                at: wf_data::cache::now_unix(),
                first_ms,
                settled_ms: seen.elapsed().as_millis() as u64,
                cards,
                suggested: best.clone(),
            };
            tokio::task::spawn_blocking(move || {
                wf_data::session::Session::update(|s| s.observe(observation));
            });
        }
        if let Some(best) = best {
            tracing::info!("reward screen captured — best pick = {best}");
        }
        if changed {
            let cache = self.cache.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || cache.save()).await {
                tracing::warn!("reward cache save task failed: {e}");
            }
        }
    }

    fn price_request(
        &self,
        slug: String,
    ) -> Option<impl std::future::Future<Output = Option<PriceUpdate>>> {
        let opts = wf_relic::PriceOpts::default();
        if self
            .cache
            .get(&slug)
            .is_some_and(|price| price.age() < opts.fresh_ttl)
        {
            return None;
        }
        let (cache, market) = (self.cache.clone(), self.market.clone());
        Some(async move {
            let (plat, status) = wf_relic::cached_plat_status(&cache, &market, &slug, opts).await;
            (status == wf_relic::FetchStatus::Ok).then_some(PriceUpdate { slug, plat })
        })
    }
}

/// The candidate slots around the middle. Whether there are 2, 3 or 4 rewards,
/// at least one of them is in these.
const MIDDLE: std::ops::Range<usize> = 2..5;

/// Blocking: capture the Warframe window and read the rewards on it. This runs
/// over and over during a mission, so it reads the rest of the screen only if
/// there is a reward in the middle.
fn capture_rewards(
    ocr: &wf_ocr::Ocr,
    regions: &wf_relic::RewardRegions,
    index: &wf_relic::ItemIndex,
) -> Result<Vec<String>> {
    let image = crate::capture::capture_warframe(None)?.image;
    let slots = regions.candidate_slots(image.width(), image.height());
    let middle = ocr_slots(&image, ocr, &slots[MIDDLE]);
    if wf_relic::select_rewards(&middle, index).is_empty() {
        return Ok(Vec::new());
    }
    let outer = ocr_slots(
        &image,
        ocr,
        &[&slots[..MIDDLE.start], &slots[MIDDLE.end..]].concat(),
    );
    let (left, right) = outer.split_at(MIDDLE.start);
    Ok(wf_relic::select_rewards(
        &[left, &middle, right].concat(),
        index,
    ))
}

//! The Relic Value tab: the expected value of every relic in the game.

use crate::*;

/// The Relics EV tab's lazy, on-expand pricing state for one relic — `None`
/// (absent from the map) means never triggered; `Loading` means a fetch is in
/// flight; `Ready` carries each reward's resolved plat price (reward item
/// name → `Option<u32>`, `None` = checked, no market listing).
#[derive(Clone)]
pub(crate) enum RelicPriceState {
    Loading,
    Ready(HashMap<String, Option<u32>>),
}

/// The Relics EV tab's per-row read-only lookups, bundled (mirroring
/// [`wf_relic::RelicContext`]) so [`BrowseApp::relic_ev_row`] doesn't carry
/// them as separate parameters.
#[derive(Clone, Copy)]
pub(crate) struct RelicEvContext<'a> {
    pub(crate) item_index: &'a Arc<ItemIndex>,
    pub(crate) quantities: &'a PartQuantities,
    pub(crate) owned_parts: &'a OwnedParts,
}

/// The tab's controls.
#[derive(Default)]
pub(crate) struct ValueView {
    search: String,
}

impl ValueView {
    /// The relics to list under each era, by code. A search matches a relic or
    /// anything it can drop.
    fn rows<'a>(&self, relics: &'a [RelicInfo]) -> Vec<(&'static str, Vec<&'a RelicInfo>)> {
        let search = Search::new(&self.search);
        TIERS
            .into_iter()
            .filter_map(|tier| {
                let mut in_tier: Vec<&RelicInfo> = relics
                    .iter()
                    .filter(|r| r.tier == tier)
                    .filter(|r| {
                        search.matches(&r.display) || r.rewards.iter().any(|rw| search.matches(&rw.item_name))
                    })
                    .collect();
                in_tier.sort_by(|a, b| a.code.cmp(&b.code));
                (!in_tier.is_empty()).then_some((tier, in_tier))
            })
            .collect()
    }
}

impl BrowseApp {
    /// Fire the Relics EV tab's lazy, on-expand price fetch for `relic`:
    /// marks it `Loading` immediately (so a re-render this same frame or the
    /// next doesn't spawn a second fetch), then resolves every reward's
    /// market slug via `item_index` and prices it, same bounded-concurrency
    /// `fetch_prices` path the Sell/Farm tabs use at launch — just triggered
    /// on demand here instead. A reward with no catalogue match keeps its
    /// entry (price `None`), so [`wf_relic::expected_value`] sees every
    /// reward accounted for once the fetch completes.
    pub(crate) fn spawn_relic_price_fetch(&self, relic: RelicInfo, item_index: Arc<ItemIndex>) {
        let relic_prices = self.relic_ev_prices.clone();
        relic_prices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(relic.display.clone(), RelicPriceState::Loading);

        let client = self.client.clone();
        let market_platform = self.market_platform.clone();
        self.rt_handle.spawn(async move {
            let market = wf_data::market::MarketClient::new(client, market_platform);
            let cache = wf_relic::price_cache();
            let resolved: Vec<(String, String)> = relic
                .rewards
                .iter()
                .filter_map(|r| {
                    item_index.best_match(&r.item_name).map(|m| (r.item_name.clone(), m.item.slug.clone()))
                })
                .collect();
            let mut prices: HashMap<String, Option<u32>> =
                fetch_prices(resolved, &cache, &market, &|_, _| {})
                    .await
                    .into_iter()
                    .map(|(k, (plat, _))| (k, plat))
                    .collect();
            for r in &relic.rewards {
                prices.entry(r.item_name.clone()).or_insert(None);
            }
            cache.save();
            relic_prices
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(relic.display, RelicPriceState::Ready(prices));
        });
    }

    /// The Relics EV tab: a 2-level tree — era (fixed order) → relic code,
    /// both collapsed by default — over the *whole* relic catalogue (unlike
    /// Relics & Plan, which only shows owned relics). Pricing is lazy: no
    /// fetch happens until a relic code's row is actually expanded, at which
    /// point [`Self::relic_ev_row`] fires [`Self::spawn_relic_price_fetch`]
    /// for just that relic's rewards.
    pub(crate) fn relics_ev_tab(&mut self, ui: &mut egui::Ui) {
        let Some((index, item_index, quantities, owned_parts)) =
            self.loaded_or_placeholder(ui, |l| {
                (
                    l.index.clone(),
                    l.item_index.clone(),
                    l.quantities.clone(),
                    l.live.owned_parts.clone(),
                )
            })
        else {
            return;
        };
        let ctx = RelicEvContext {
            item_index: &item_index,
            quantities: &quantities,
            owned_parts: &owned_parts,
        };

        search_ui(ui, &mut self.relic_value.search);
        ui.add_space(6.0);

        // Read fresh each frame, like the Owned tab — cheap (a local file)
        // and this tab has no poll-driven `Live` counterpart of its own.
        let owned_counts = OwnedInventory::open()
            .relics()
            .map(|s| wf_relic::owned_counts(&s.value))
            .unwrap_or_default();

        let force_open = Search::new(&self.relic_value.search).force_open();

        egui::ScrollArea::vertical().show(ui, |ui| {
            for (tier, relics) in self.relic_value.rows(index.all()) {
                egui::CollapsingHeader::new(format!("{tier}  ({})", relics.len()))
                    .id_salt(("relic_ev_tier", tier))
                    .default_open(false)
                    .open(force_open)
                    .show(ui, |ui| {
                        for relic in relics {
                            let owned = owned_counts.get(&relic.display).copied().unwrap_or(0);
                            self.relic_ev_row(ui, relic, &ctx, owned, force_open);
                        }
                    });
            }
        });
    }

    /// One relic's row in the Relics EV tab's tree: a collapsed-by-default
    /// header carrying the owned-count badge (if any) and, once priced, the
    /// Intact/Radiant EV; expanding it fires the lazy price fetch (once —
    /// guarded by `pricing.is_none()`, since a spawned fetch immediately
    /// marks itself `Loading`) and shows a per-reward table meanwhile.
    pub(crate) fn relic_ev_row(
        &self,
        ui: &mut egui::Ui,
        relic: &RelicInfo,
        ctx: &RelicEvContext<'_>,
        owned: u32,
        force_open: Option<bool>,
    ) {
        let RelicEvContext { item_index, quantities, owned_parts } = *ctx;
        let pricing =
            self.relic_ev_prices.lock().unwrap_or_else(|p| p.into_inner()).get(&relic.display).cloned();

        let mut header = relic.display.clone();
        if owned > 0 {
            header.push_str(&format!("  (owned {owned})"));
        }
        match &pricing {
            Some(RelicPriceState::Ready(prices)) => {
                let intact = wf_relic::expected_value(&relic.rewards, prices, EvRefinement::Intact);
                let radiant = wf_relic::expected_value(&relic.rewards, prices, EvRefinement::Radiant);
                if let (Some(intact), Some(radiant)) = (intact, radiant) {
                    header.push_str(&format!(
                        "  INT: {intact:.0}p  RAD: {radiant:.0}p (+{:.0})",
                        radiant - intact
                    ));
                }
            }
            Some(RelicPriceState::Loading) => header.push_str("  pricing…"),
            None => {}
        }

        let response = egui::CollapsingHeader::new(header)
            .id_salt(("relic_ev_code", &relic.display))
            .default_open(false)
            .open(force_open)
            .show(ui, |ui| {
                egui::Grid::new(format!("relic_ev_grid_{}", relic.display))
                    .num_columns(5)
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("reward");
                        ui.strong("ducats");
                        ui.strong("plat");
                        ui.strong("owned");
                        ui.strong("need");
                        ui.end_row();

                        for reward in &relic.rewards {
                            ui.horizontal(|ui| {
                                rarity_pip(ui, &reward.rarity);
                                ui.label(&reward.item_name);
                            });

                            let ducats = item_index
                                .best_match(&reward.item_name)
                                .and_then(|m| m.item.ducats)
                                .map(|d| format!("{d}d"))
                                .unwrap_or_else(|| "—".to_string());
                            ui.label(ducats);

                            let plat = match &pricing {
                                Some(RelicPriceState::Ready(prices)) => {
                                    prices.get(&reward.item_name).copied().flatten()
                                }
                                _ => None,
                            };
                            ui.label(plat_str(plat));

                            // Highlight a reward whose specific Prime Part
                            // still falls short of its build quantity — the
                            // same owned/need vocabulary the Equipment tree
                            // and Relics & Plan tab already speak.
                            let pp = wf_relic::prime_part(&reward.item_name);
                            let part_owned = owned_parts.count(&pp);
                            let need = quantities.get(&pp);
                            let short = need.is_some_and(|n| part_owned.unwrap_or(0) < n);
                            let owned_cell = owned_count_cell(part_owned);
                            let need_cell = need_count_cell(need);
                            if short {
                                ui.colored_label(STALE_COLOR, owned_cell);
                                ui.colored_label(STALE_COLOR, need_cell);
                            } else {
                                ui.weak(owned_cell);
                                ui.weak(need_cell);
                            }
                            ui.end_row();
                        }
                    });
            });

        if response.body_returned.is_some() && pricing.is_none() {
            self.spawn_relic_price_fetch(relic.clone(), item_index.clone());
        }
    }
}

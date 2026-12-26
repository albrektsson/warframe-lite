//! The Sell Relics tab: what owned relics are worth unopened.

use crate::*;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SellFilter {
    All,
    PureSell,
    StillHasValue,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum SellSort {
    Price,
    Owned,
    Unmastered,
    Alphabetical,
}

/// The tab's controls.
pub(crate) struct SellView {
    tiers: HashSet<String>,
    status: SellFilter,
    sort: SellSort,
}

impl Default for SellView {
    fn default() -> Self {
        Self { tiers: HashSet::new(), status: SellFilter::All, sort: SellSort::Price }
    }
}

impl SellView {
    fn controls(&mut self, ui: &mut egui::Ui) {
        tier_filter_ui(ui, &mut self.tiers);
        ui.horizontal(|ui| {
            ui.label("Show:");
            ui.selectable_value(&mut self.status, SellFilter::All, "All");
            ui.selectable_value(&mut self.status, SellFilter::PureSell, "Pure sell");
            ui.selectable_value(&mut self.status, SellFilter::StillHasValue, "Still has value");
            ui.add_space(12.0);
            ui.label("Sort:");
            ui.selectable_value(&mut self.sort, SellSort::Price, "Price");
            ui.selectable_value(&mut self.sort, SellSort::Owned, "Owned");
            ui.selectable_value(&mut self.sort, SellSort::Unmastered, "Unmastered");
            ui.selectable_value(&mut self.sort, SellSort::Alphabetical, "Alphabetical");
        });
    }

    /// The relics to list, each with its price from `price`.
    fn rows(&self, picks: Vec<RelicPick>, price: impl Fn(&RelicPick) -> SellPrice) -> Vec<(RelicPick, SellPrice)> {
        let mut rows: Vec<_> = picks
            .into_iter()
            .filter(|p| tier_matches(&self.tiers, wf_relic::tier_of(&p.display)))
            .filter(|p| match self.status {
                SellFilter::All => true,
                SellFilter::PureSell => p.unmastered.is_empty(),
                SellFilter::StillHasValue => !p.unmastered.is_empty(),
            })
            .map(|p| {
                let price = price(&p);
                (p, price)
            })
            .collect();
        match self.sort {
            SellSort::Price => rows.sort_by_key(|(p, price)| std::cmp::Reverse((price.rank(), p.unmastered.len()))),
            SellSort::Owned => rows.sort_by_key(|(p, _)| std::cmp::Reverse(p.count)),
            SellSort::Unmastered => rows.sort_by_key(|(p, _)| std::cmp::Reverse(p.unmastered.len())),
            SellSort::Alphabetical => rows.sort_by(|(a, _), (b, _)| a.display.cmp(&b.display)),
        }
        rows
    }
}

/// The Sell tab's `part` column: the relic's worst-off unmastered Prime Part
/// (see [`wf_relic::PrimePartGroup`]'s sibling, `wf_relic::RelicPick::parts_owned`),
/// e.g. `"Receiver"` or `"Receiver (+2 more)"` when other unmastered parts
/// remain besides the one shown. Empty for a relic with no unmastered
/// rewards at all. Owned/need counts for this part render in their own
/// columns via [`owned_count_cell`]/[`need_count_cell`].
pub(crate) fn worst_off_part_cell(summary: &Option<wf_relic::PartsOwnedSummary>) -> String {
    let Some(s) = summary else { return String::new() };
    let more = if s.more > 0 { format!(" (+{} more)", s.more) } else { String::new() };
    format!("{}{more}", s.part.part)
}

impl BrowseApp {
    pub(crate) fn sell_tab(&mut self, ui: &mut egui::Ui) {
        let Some((picks, owned_age_range, ages, priceable_relic_slugs, index, mastery_known)) =
            self.loaded_or_placeholder(ui, |l| {
                (
                    l.live.sell_picks.clone(),
                    l.live.owned_age_range,
                    l.live.ages.clone(),
                    l.live.priceable_relic_slugs.clone(),
                    l.index.clone(),
                    l.mastery.set.is_known(),
                )
            })
        else {
            return;
        };
        // Reads the same relic-level `LazyPrices` the Relics & Plan tab
        // does (see ADR-0012) — whichever of the two the player opens first
        // legitimately triggers the fetch the other one needs too.
        self.ensure_lazy_prices(
            priceable_relic_slugs.iter().map(|s| (s.clone(), s.clone())).collect(),
            &self.relics_plan_relic_prices,
        );
        let Some(picks) = picks else {
            ui.label(NO_OWNED_DATA_MSG);
            return;
        };

        self.sell.controls(ui);
        ui.add_space(4.0);

        owned_age_label(ui, owned_age_range);

        if picks.is_empty() {
            ui.label("no owned relics found");
            return;
        }

        let rows = self.sell.rows(picks, |p| match relic_slug(&index, &p.display) {
            Some(slug) => {
                SellPrice { offer: self.offers.get(&slug), ask: self.relics_plan_relic_prices.get(&slug) }
            }
            None => SellPrice { offer: Lazy::Ready(None), ask: Lazy::Ready(p.plat) },
        });
        if show_if_filtered_empty(ui, &rows) {
            return;
        }

        egui::ScrollArea::both().show(ui, |ui| {
            egui::Grid::new("sell_grid").num_columns(9).striped(true).show(ui, |ui| {
                ui.strong("relic");
                ui.strong("owned");
                ui.strong("best offer");
                ui.strong("listed from");
                ui.strong("unmastered");
                ui.strong("worst-off part");
                ui.strong("part owned");
                ui.strong("part need");
                ui.strong("scanned");
                ui.end_row();

                for (p, price) in &rows {
                    ui.label(&p.display);
                    ui.label(p.count.to_string());
                    ui.label(offer_str(price.offer));
                    ui.label(lazy_price_str(price.ask));
                    if mastery_known {
                        ui.label(p.unmastered.len().to_string());
                    } else {
                        ui.label("?");
                    }
                    ui.label(worst_off_part_cell(&p.parts_owned));
                    ui.label(p.parts_owned.as_ref().map(|s| owned_count_cell(s.owned)).unwrap_or_default());
                    ui.label(p.parts_owned.as_ref().map(|s| need_count_cell(s.need)).unwrap_or_default());
                    ui.label(age_cell(&ages, &p.display));
                    ui.end_row();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(display: &str, count: u32, unmastered: &[&str]) -> RelicPick {
        RelicPick {
            display: display.to_string(),
            count,
            unmastered: unmastered.iter().map(|s| s.to_string()).collect(),
            plat: None,
            parts_owned: None,
        }
    }

    fn picks() -> Vec<RelicPick> {
        vec![pick("Axi A1", 1, &[]), pick("Lith B2", 5, &["Bo Prime"]), pick("Neo C3", 2, &[])]
    }

    fn listed(view: &SellView) -> Vec<String> {
        // Axi A1 is listed high but nobody buys it; Lith B2's price is on its way.
        let price = |p: &RelicPick| match p.display.as_str() {
            "Axi A1" => SellPrice { offer: Lazy::Ready(None), ask: Lazy::Ready(Some(60)) },
            "Neo C3" => SellPrice { offer: Lazy::Ready(Some(5)), ask: Lazy::Ready(Some(8)) },
            _ => SellPrice { offer: Lazy::Loading, ask: Lazy::Loading },
        };
        view.rows(picks(), price).into_iter().map(|(p, _)| p.display).collect()
    }

    #[test]
    fn what_a_buyer_offers_ranks_above_what_sellers_ask() {
        assert_eq!(listed(&SellView::default()), ["Neo C3", "Axi A1", "Lith B2"]);
    }

    #[test]
    fn filters_and_sorts_combine() {
        let view = SellView { status: SellFilter::PureSell, sort: SellSort::Alphabetical, ..Default::default() };
        assert_eq!(listed(&view), ["Axi A1", "Neo C3"]);
        let view = SellView { sort: SellSort::Owned, ..Default::default() };
        assert_eq!(listed(&view), ["Lith B2", "Neo C3", "Axi A1"]);
        let view = SellView { tiers: HashSet::from(["Lith".to_string()]), ..Default::default() };
        assert_eq!(listed(&view), ["Lith B2"]);
    }
}

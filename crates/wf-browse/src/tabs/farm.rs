//! The Farm Relics tab: owned relics worth cracking for a part to sell.

use crate::*;

/// Ordinal for sorting by rarity (Rare highest), matching Warframe's own
/// Common < Uncommon < Rare ordering.
pub(crate) fn rarity_rank(rarity: &str) -> u8 {
    match rarity.to_ascii_lowercase().as_str() {
        "rare" => 2,
        "uncommon" => 1,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FarmSort {
    Price,
    Owned,
    Alphabetical,
    Rarity,
}

/// The tab's controls.
pub(crate) struct FarmView {
    tiers: HashSet<String>,
    sort: FarmSort,
}

impl Default for FarmView {
    fn default() -> Self {
        Self { tiers: HashSet::new(), sort: FarmSort::Price }
    }
}

impl FarmView {
    fn controls(&mut self, ui: &mut egui::Ui) {
        tier_filter_ui(ui, &mut self.tiers);
        ui.horizontal(|ui| {
            ui.label("Sort:");
            ui.selectable_value(&mut self.sort, FarmSort::Price, "Price");
            ui.selectable_value(&mut self.sort, FarmSort::Owned, "Owned");
            ui.selectable_value(&mut self.sort, FarmSort::Alphabetical, "Alphabetical");
            ui.selectable_value(&mut self.sort, FarmSort::Rarity, "Rarity");
        });
    }

    /// The relics to list. `picks` arrive ranked by price.
    fn rows(&self, mut picks: Vec<FarmPick>) -> Vec<FarmPick> {
        picks.retain(|p| tier_matches(&self.tiers, wf_relic::tier_of(&p.display)));
        match self.sort {
            FarmSort::Price => {}
            FarmSort::Owned => picks.sort_by_key(|p| std::cmp::Reverse(p.count)),
            FarmSort::Alphabetical => picks.sort_by(|a, b| a.display.cmp(&b.display)),
            FarmSort::Rarity => {
                picks.sort_by_key(|p| std::cmp::Reverse((rarity_rank(&p.rarity), p.plat.unwrap_or(0))))
            }
        }
        picks
    }
}

impl BrowseApp {
    pub(crate) fn farm_tab(&mut self, ui: &mut egui::Ui) {
        let prices = self.reward_prices.snapshot();
        let Some((picks, targets, owned_age_range, ages)) = self.loaded_or_placeholder(ui, |l| {
            // Ranked here, not on the poll tick: a relic's best reward changes
            // as prices arrive.
            let picks = l
                .live
                .owned_counts
                .as_ref()
                .map(|counts| wf_relic::farm_picks(counts, &prices, &l.index, &l.mastery.set));
            (picks, l.live.reward_targets.clone(), l.live.owned_age_range, l.live.ages.clone())
        }) else {
            return;
        };
        self.ensure_lazy_prices(targets.clone(), &self.reward_prices);
        let Some(picks) = picks else {
            ui.label(NO_OWNED_DATA_MSG);
            return;
        };

        self.farm.controls(ui);
        ui.add_space(4.0);

        owned_age_label(ui, owned_age_range);

        if picks.is_empty() {
            ui.label("no owned relics have an already-mastered prime reward to farm");
            return;
        }

        let picks = self.farm.rows(picks);
        if show_if_filtered_empty(ui, &picks) {
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("farm_grid").num_columns(6).striped(true).show(ui, |ui| {
                ui.strong("relic");
                ui.strong("owned");
                ui.strong("best mastered reward");
                ui.strong("plat");
                ui.strong("rarity");
                ui.strong("scanned");
                ui.end_row();

                for p in &picks {
                    let plat = target_price_str(&self.reward_prices, &targets, &p.best_reward);
                    ui.label(&p.display);
                    ui.label(p.count.to_string());
                    ui.label(&p.best_reward);
                    ui.label(plat);
                    ui.horizontal(|ui| {
                        rarity_pip(ui, &p.rarity);
                        ui.colored_label(rarity_color(&p.rarity), &p.rarity);
                    });
                    ui.label(age_cell(&ages, &p.display));
                    ui.end_row();
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "crack the relic and sell only this part — or run a 4-player radiant share on it \
                 to maximize the odds of rolling it",
            )
            .small()
            .weak(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rarity_sorts_rare_first_then_by_price() {
        let pick = |display: &str, rarity: &str, plat| FarmPick {
            display: display.to_string(),
            count: 1,
            best_reward: String::new(),
            plat,
            rarity: rarity.to_string(),
        };
        let picks = vec![
            pick("Axi A1", "Common", Some(90)),
            pick("Axi B1", "Rare", None),
            pick("Lith C1", "Rare", Some(5)),
            pick("Axi D1", "Uncommon", Some(1)),
        ];
        let listed = |view: FarmView| -> Vec<String> {
            view.rows(picks.clone()).into_iter().map(|p| p.display).collect()
        };
        let by_rarity = FarmView { sort: FarmSort::Rarity, ..Default::default() };
        assert_eq!(listed(by_rarity), ["Lith C1", "Axi B1", "Axi D1", "Axi A1"]);
        let axi = FarmView { tiers: HashSet::from(["Axi".to_string()]), ..Default::default() };
        assert_eq!(listed(axi), ["Axi A1", "Axi B1", "Axi D1"]);
    }
}

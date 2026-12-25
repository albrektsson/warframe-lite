//! The Buy or Farm Parts tab: what each unmastered Prime still needs.

use crate::*;

impl BrowseApp {
    /// The full-BOM "Buy or Farm" tab: every part of every unmastered Prime,
    /// split into what's still missing (with its cheapest sourcing relic and
    /// price) and what's already covered, plus each Prime's Set price and
    /// total gap-fill cost — so buying the Set can be weighed against farming
    /// the missing pieces.
    pub(crate) fn buy_or_farm_tab(&mut self, ui: &mut egui::Ui) {
        let Some((plans, ages, unmastered_primes, item_index)) = self.loaded_or_placeholder(ui, |l| {
            (l.live.bom_plans.clone(), l.live.ages.clone(), l.live.unmastered_primes.clone(), l.item_index.clone())
        }) else {
            return;
        };
        // Reads the same Set-price `LazyPrices` the Relics & Plan tab does
        // (see ADR-0012) — whichever of the two the player opens first
        // legitimately triggers the fetch the other one needs too.
        self.ensure_lazy_prices(
            set_price_targets(&unmastered_primes, &item_index),
            &self.relics_plan_set_prices,
        );

        if plans.is_empty() {
            ui.label("no unmastered primes found");
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for p in &plans {
                let total = p.covered + p.gaps.len();
                ui.horizontal(|ui| {
                    ui.strong(&p.prime);
                    ui.weak(format!("{}/{total} parts covered", p.covered));
                    ui.weak(format!(
                        "Set: {}",
                        lazy_price_str(self.relics_plan_set_prices.get(&p.prime))
                    ));
                    ui.weak(format!("cost to fill: {}", plat_str(p.cost_to_fill)));
                });
                if p.gaps.is_empty() {
                    ui.weak("all parts covered");
                } else {
                    egui::Grid::new(format!("buy_or_farm_grid_{}", p.prime))
                        .num_columns(4)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.strong("part");
                            ui.strong("owned");
                            ui.strong("need");
                            ui.strong("cheapest relic");
                            ui.end_row();

                            for g in &p.gaps {
                                let relic = g
                                    .relics
                                    .first()
                                    .map(|r| {
                                        let stale = stale_marker(&ages, &r.relic_display);
                                        format!("{} ({}){stale}", r.relic_display, plat_str(r.plat))
                                    })
                                    .unwrap_or_else(|| "—".to_string());
                                ui.label(&g.part.part);
                                ui.label(owned_count_cell(g.owned));
                                ui.label(need_count_cell(g.build_quantity));
                                ui.label(relic);
                                ui.end_row();
                            }
                        });
                }
                ui.add_space(6.0);
            }
        });
    }
}

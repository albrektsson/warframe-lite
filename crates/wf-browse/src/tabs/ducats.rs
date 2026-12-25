//! The Ducats tab: owned parts by ducats per platinum.

use crate::*;

/// Shown on the Ducats tab when no Prime Part has been scanned yet.
pub(crate) const NO_OWNED_PARTS_MSG: &str = "no owned Prime Part data yet. Run `wf-lite overlay` (or the tray) \
     and open the in-game Inventory/Sell screen once — it scans automatically as you scroll.";

/// The tab's controls.
pub(crate) struct DucatsView {
    /// Only parts of already mastered Primes, which no build needs any more.
    mastered_only: bool,
}

impl Default for DucatsView {
    fn default() -> Self {
        Self { mastered_only: true }
    }
}

impl DucatsView {
    /// The parts to list. `picks` arrive ranked by efficiency.
    fn rows(&self, mut picks: Vec<DucatPick>) -> Vec<DucatPick> {
        picks.retain(|p| !self.mastered_only || p.mastered == Some(true));
        picks
    }
}

impl BrowseApp {
    /// The Ducats tab: every owned Prime Part ranked by Ducat efficiency
    /// (ducats ÷ plat, descending — see CONTEXT.md) — warframe.market's own
    /// "which parts are worth trading in for ducats over listing" question,
    /// applied to what's actually in inventory. Defaults to mastered-primes-
    /// only (pure ducat-fodder, nothing lost by dumping them); toggling it
    /// off reveals every owned part, including ones a build still needs.
    pub(crate) fn ducats_tab(&mut self, ui: &mut egui::Ui) {
        let prices = self.part_prices.snapshot();
        let Some((picks, targets)) = self.loaded_or_placeholder(ui, |l| {
            // Ranked here, not on the poll tick, so the order follows prices as
            // they arrive.
            let picks = wf_relic::ducat_picks(
                &l.live.owned_parts,
                &l.part_market,
                &prices,
                &l.quantities,
                &l.mastery.set,
            );
            (picks, l.live.part_targets.clone())
        }) else {
            return;
        };
        self.ensure_lazy_prices(targets.clone(), &self.part_prices);

        if picks.is_empty() {
            ui.label(NO_OWNED_PARTS_MSG);
            return;
        }

        ui.checkbox(&mut self.ducats.mastered_only, "Mastered primes only");
        ui.add_space(4.0);

        let rows = self.ducats.rows(picks);
        if rows.is_empty() {
            ui.label("no owned parts match the current filter");
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("ducats_grid").num_columns(6).striped(true).show(ui, |ui| {
                ui.strong("part");
                ui.strong("owned");
                ui.strong("need");
                ui.strong("ducats");
                ui.strong("plat");
                ui.strong("efficiency");
                ui.end_row();

                for p in &rows {
                    ui.label(p.part.to_string());
                    ui.label(p.owned.to_string());
                    ui.label(need_count_cell(p.build_quantity));
                    ui.label(p.ducats.map(|d| format!("{d}d")).unwrap_or_else(|| "—".to_string()));
                    ui.label(target_price_str(&self.part_prices, &targets, &wf_relic::reward_label(&p.part)));
                    ui.label(
                        p.efficiency.map(|e| format!("{e:.2}")).unwrap_or_else(|| "—".to_string()),
                    );
                    ui.end_row();
                }
            });
        });
    }
}

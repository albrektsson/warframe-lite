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
        picks.retain(|p| !self.mastered_only || p.mastered);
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
        let Some(picks) = self.loaded_or_placeholder(ui, |l| l.live.ducat_picks.clone()) else {
            return;
        };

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
                    ui.label(plat_str(p.plat));
                    ui.label(
                        p.efficiency.map(|e| format!("{e:.2}")).unwrap_or_else(|| "—".to_string()),
                    );
                    ui.end_row();
                }
            });
        });
    }
}

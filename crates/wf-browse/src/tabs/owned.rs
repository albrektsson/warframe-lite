//! The Owned Relics tab: the raw scanned inventory, and clearing it.

use crate::*;

/// Order refinements display in: Intact first, Radiant last.
pub(crate) fn refinement_rank(r: wf_relic::Refinement) -> u8 {
    match r {
        wf_relic::Refinement::Intact => 0,
        wf_relic::Refinement::Exceptional => 1,
        wf_relic::Refinement::Flawless => 2,
        wf_relic::Refinement::Radiant => 3,
    }
}

type OwnedRow = (String, wf_relic::Refinement, wf_relic::OwnedEntry);

/// The tab's controls.
#[derive(Default)]
pub(crate) struct OwnedView {
    search: String,
    /// Must be ticked before "reset all" is clickable — a guard against an
    /// accidental click on a destructive, ADR-0010 action.
    reset_confirm: bool,
}

impl OwnedView {
    /// Every scanned entry whose relic matches the search, by relic then
    /// refinement.
    fn rows(&self, owned: wf_relic::OwnedRelics) -> Vec<OwnedRow> {
        let search = Search::new(&self.search);
        let mut rows: Vec<OwnedRow> = owned
            .into_iter()
            .filter(|(code, _)| search.matches(code))
            .flat_map(|(code, by_ref)| by_ref.into_iter().map(move |(r, e)| (code.clone(), r, e)))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0).then(refinement_rank(a.1).cmp(&refinement_rank(b.1))));
        rows
    }
}

impl BrowseApp {
    /// Raw owned-relic inventory, across every refinement (unlike the
    /// Intact-only Relics/Sell/Farm tabs) — where a specific `(code,
    /// refinement)` entry can be cleared, or the whole set reset. See
    /// ADR-0010: a narrow, user-initiated exception to ADR-0003, needed
    /// because a depleted refined relic's card disappears from the in-game
    /// screen entirely (no eye icon), so no future scan can ever clear it.
    /// Reads `owned-relics.json` fresh every frame rather than through
    /// [`Live`] — cheap (a local file), and lets a clear/reset take effect
    /// immediately instead of waiting for [`POLL_INTERVAL`].
    pub(crate) fn owned_tab(&mut self, ui: &mut egui::Ui) {
        let inventory = OwnedInventory::open();
        let Some(owned) = inventory.relics().map(|s| s.value) else {
            ui.label(NO_OWNED_DATA_MSG);
            return;
        };

        ui.horizontal(|ui| {
            ui.checkbox(&mut self.owned.reset_confirm, "I understand this deletes all scanned relic data");
            if ui
                .add_enabled(self.owned.reset_confirm, egui::Button::new("Reset all owned-relic data"))
                .clicked()
            {
                if let Err(e) = inventory.reset_relics() {
                    tracing::warn!("could not reset owned relics: {e:#}");
                }
                self.owned.reset_confirm = false;
            }
        });
        ui.separator();

        search_ui(ui, &mut self.owned.search);
        ui.add_space(4.0);

        let rows = self.owned.rows(owned);
        ui.label(format!("{} entries", rows.len()));
        ui.add_space(4.0);

        let mut to_clear: Option<(String, wf_relic::Refinement)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("owned_grid").num_columns(5).striped(true).show(ui, |ui| {
                ui.strong("relic");
                ui.strong("refinement");
                ui.strong("status");
                ui.strong("age");
                ui.strong("");
                ui.end_row();

                for (code, refinement, entry) in &rows {
                    ui.label(code);
                    ui.label(format!("{refinement:?}"));
                    let status = match &entry.count {
                        Some(c) => format!("x{}", c.value),
                        None => "seen".to_string(),
                    };
                    ui.label(status);
                    let age = entry
                        .count
                        .as_ref()
                        .map(|c| wf_data::cache::format_age(c.age()))
                        .unwrap_or_else(|| "—".to_string());
                    ui.label(age);
                    if ui.button("Clear").clicked() {
                        to_clear = Some((code.clone(), *refinement));
                    }
                    ui.end_row();
                }
            });
        });

        if let Some((code, refinement)) = to_clear {
            if let Err(e) = inventory.clear_relic(&code, refinement) {
                tracing::warn!("could not clear {code}: {e:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_relic::Refinement::{Intact, Radiant};

    #[test]
    fn entries_are_listed_by_relic_then_refinement() {
        let mut owned = wf_relic::OwnedRelics::new();
        for (code, refinement) in [("Neo N1", Intact), ("Axi A1", Radiant), ("Axi A1", Intact)] {
            wf_relic::mark_seen(&mut owned, code, refinement);
        }
        let listed = |search: &str| -> Vec<(String, wf_relic::Refinement)> {
            let view = OwnedView { search: search.to_string(), ..Default::default() };
            view.rows(owned.clone()).into_iter().map(|(code, r, _)| (code, r)).collect()
        };
        let axi = [("Axi A1".to_string(), Intact), ("Axi A1".to_string(), Radiant)];
        assert_eq!(listed("axi"), axi);
        assert_eq!(listed("").len(), 3);
    }
}

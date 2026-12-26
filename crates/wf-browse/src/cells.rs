//! Bits of UI and formatting more than one tab uses.

use egui::collapsing_header::{paint_default_icon, CollapsingState};

use crate::*;

/// Shown where owned relics belong while none have been scanned.
pub(crate) const NO_OWNED_RELICS_MSG: &str = "No relics scanned yet. Use Scan Memory in Settings, or open Void Relics \
     in the game while the overlay runs.";

/// Relic tiers with Fissures of their own, in drop order.
pub(crate) const TIERS: [&str; 5] = ["Lith", "Meso", "Neo", "Axi", "Requiem"];

/// A small filled circle in the color of a drop's rarity, which its chance gives
/// away; the drop tables call most common drops uncommon.
pub(crate) fn rarity_pip(ui: &mut egui::Ui, reward: &wf_relic::RelicReward) {
    let color = match reward.intact_chance {
        chance if chance <= 6.0 => RARITY_RARE_COLOR,
        chance if chance <= 18.0 => RARITY_UNCOMMON_COLOR,
        _ => RARITY_COMMON_COLOR,
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().circle_filled(rect.center(), 4.0, color);
    }
}

/// A lazily fetched price: `"…"` until it's known, `"no listing"` if nobody
/// sells it (see ADR-0012).
pub(crate) fn lazy_price_str(price: Lazy<u32>) -> String {
    match price {
        Lazy::Ready(Some(plat)) => format!("{plat}p"),
        Lazy::Ready(None) => "no listing".to_string(),
        Lazy::Loading => "…".to_string(),
    }
}

/// A best offer and lowest asking price that order what to sell, best last.
pub(crate) type SellRank = (Option<u32>, Option<u32>);

/// What selling something brings: the best offer from a buyer who is online
/// now, and the lowest price others ask for it. An asking price alone can be one
/// seller's wish, so any offer ranks above none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SellPrice {
    pub(crate) offer: Lazy<u32>,
    pub(crate) ask: Lazy<u32>,
}

impl SellPrice {
    /// Sorts the best price to sell at last.
    pub(crate) fn rank(&self) -> SellRank {
        let known = |price| match price {
            Lazy::Ready(plat) => plat,
            Lazy::Loading => None,
        };
        (known(self.offer), known(self.ask))
    }

    /// What it sells for, in a word or two.
    pub(crate) fn short(&self) -> String {
        match self.offer {
            Lazy::Ready(Some(plat)) => format!("sells for {plat}p"),
            offer => offer_str(offer),
        }
    }
}

/// The best buyer's offer: `"…"` until it's known, `"no buyer"` without one.
pub(crate) fn offer_str(offer: Lazy<u32>) -> String {
    match offer {
        Lazy::Ready(None) => "no buyer".to_string(),
        offer => lazy_price_str(offer),
    }
}

/// The words of a search, for [`names_it`].
pub(crate) fn words_of(search: &str) -> Vec<String> {
    search.to_lowercase().split_whitespace().map(str::to_string).collect()
}

/// Whether every one of `words` starts a word of `name`.
pub(crate) fn names_it(words: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    words.iter().all(|word| name.split_whitespace().any(|part| part.starts_with(word.as_str())))
}

/// A tab's search box, as wide as the window.
pub(crate) fn search_ui(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(f32::INFINITY));
}

/// A row of choices, one of which is picked.
pub(crate) fn choices_ui<T: PartialEq + Copy>(ui: &mut egui::Ui, picked: &mut T, choices: &[(T, &str)]) {
    for (choice, label) in choices {
        ui.selectable_value(picked, *choice, *label);
    }
}

pub(crate) fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).size(16.0).strong());
}

/// One entry of a tab's list: its name and `head` on a line, and `body` under it
/// once opened. Returns whether the line is on screen.
pub(crate) fn list_row(
    ui: &mut egui::Ui,
    key: impl egui::AsIdSalt,
    default_open: bool,
    name: &str,
    head: impl FnOnce(&mut egui::Ui),
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    let id = ui.make_persistent_id((key, default_open));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let header = ui.horizontal(|ui| {
        state.show_toggle_button(ui, paint_default_icon);
        if ui.link(name).clicked() {
            state.toggle(ui);
        }
        head(ui);
    });
    let visible = ui.is_rect_visible(header.response.rect);
    state.show_body_indented(&header.response, ui, body);
    visible
}

/// The rest of a [`list_row`]'s line: `right` from the right edge inwards, and
/// `summary` in whatever room that leaves.
pub(crate) fn summary_and_right(ui: &mut egui::Ui, summary: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        right(ui);
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(summary).truncate());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_searched_for_has_to_start_one_in_the_name() {
        let found = |search: &str| names_it(&words_of(search), "Rhino Prime Neuroptics");
        assert!(found("") && found(" RHINO neuro "));
        assert!(!found("hino") && !found("rhino chassis"));
    }

    #[test]
    fn a_price_tells_loading_unlisted_and_priced_apart() {
        assert_eq!(lazy_price_str(Lazy::Ready(Some(7))), "7p");
        assert_eq!(lazy_price_str(Lazy::Ready(None)), "no listing");
        assert_eq!(lazy_price_str(Lazy::Loading), "…");
        let price = |offer| SellPrice { offer, ask: Lazy::Ready(Some(9)) }.short();
        assert_eq!(price(Lazy::Ready(Some(7))), "sells for 7p");
        assert_eq!(price(Lazy::Ready(None)), "no buyer");
        assert_eq!(price(Lazy::Loading), "…");
    }
}

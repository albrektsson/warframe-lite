//! Bits of UI and formatting more than one tab uses.

use crate::*;

/// Shown on the Relics & Plan, Sell, and Farm tabs when no relic scan has
/// happened yet.
pub(crate) const NO_OWNED_DATA_MSG: &str = "no owned-relic data yet. Run `wf-lite overlay` (or the tray) and \
     open the in-game Void Relics screen once — it scans automatically as you scroll.";

/// Relic tiers offered by the tier-filter checkboxes, in drop order.
pub(crate) const TIERS: [&str; 5] = ["Lith", "Meso", "Neo", "Axi", "Requiem"];

/// The era prefix of a relic display label matches one of these checkboxes.
pub(crate) fn tier_filter_ui(ui: &mut egui::Ui, selected: &mut HashSet<String>) {
    ui.horizontal(|ui| {
        ui.label("Tier:");
        for tier in TIERS {
            let mut checked = selected.contains(tier);
            if ui.checkbox(&mut checked, tier).changed() {
                if checked {
                    selected.insert(tier.to_string());
                } else {
                    selected.remove(tier);
                }
            }
        }
    });
}

/// An empty filter set means "no filter" — every tier passes.
pub(crate) fn tier_matches(selected: &HashSet<String>, tier: &str) -> bool {
    selected.is_empty() || selected.contains(tier)
}

/// A small filled circle in a drop's rarity color — drawn rather than a
/// bundled bitmap, since neither WFCD dataset this app already draws from
/// (`warframe-drop-data`, `warframe-items`) ships a rarity icon asset to
/// bundle; this reproduces the same color the in-game reward screen uses.
pub(crate) fn rarity_pip(ui: &mut egui::Ui, rarity: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().circle_filled(rect.center(), 4.0, rarity_color(rarity));
    }
}

/// The owned-relic freshness line shared by the Relics & Plan, Sell, and Farm
/// tabs. Counts are stamped per relic (see ADR-0005), so this summarises the
/// span: a single age when everything was seen together, else "newest – oldest".
pub(crate) fn owned_age_label(ui: &mut egui::Ui, range: Option<(Duration, Duration)>) {
    if let Some((newest, oldest)) = range {
        let text = if newest == oldest {
            format!("owned relics scanned {}", wf_data::cache::format_age(oldest))
        } else {
            format!(
                "owned relics scanned {} – {}",
                wf_data::cache::format_age(newest),
                wf_data::cache::format_age(oldest)
            )
        };
        ui.label(text);
        ui.add_space(6.0);
    }
}

/// A per-relic "last scanned" cell: dimmed when fresh, amber when stale, "—"
/// when the relic has no Intact scan on record.
pub(crate) fn age_cell(ages: &HashMap<String, Duration>, display: &str) -> egui::RichText {
    match ages.get(display) {
        Some(age) => {
            let text = egui::RichText::new(wf_data::cache::format_age(*age)).small();
            if *age >= wf_relic::STALE_AFTER {
                text.color(STALE_COLOR)
            } else {
                text.weak()
            }
        }
        None => egui::RichText::new("—").small().weak(),
    }
}

/// A compact stale marker (`" ⚠3d ago"`) appended to a relic token in the plan
/// breakdown; empty when the relic is fresh or unscanned.
pub(crate) fn stale_marker(ages: &HashMap<String, Duration>, display: &str) -> String {
    match ages.get(display) {
        Some(age) if *age >= wf_relic::STALE_AFTER => format!(" ⚠{}", wf_data::cache::format_age(*age)),
        _ => String::new(),
    }
}

/// Render a resolved plat price, or `"—"` when unresolved — the shared
/// convention across the Farm tab's mastered-reward prices, which stay
/// eagerly fetched at launch and never need a distinct "still loading" state.
pub(crate) fn plat_str(v: Option<u32>) -> String {
    v.map(|v| format!("{v}p")).unwrap_or_else(|| "—".into())
}

/// Render a lazily-fetched, auto-retrying price cell (see [`lazy`]):
/// the resolved plat price once known, `"…"` while a fetch is in flight,
/// hasn't started yet, or is waiting out its retry cooldown, or an explicit
/// `"no listing"` once a fetch has genuinely resolved to no price — distinct
/// states instead of blank space that reads as broken (see ADR-0012). Used by
/// the Relics & Plan, Sell, and Buy or Farm tabs wherever `plat_str` used to
/// render a relic-slug or built-prime-name price.
///
/// Pass it what [`LazyMap::get`] says now rather than a plan's or pick's own
/// price: those are only as fresh as the last [`Live::compute`] tick.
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
}

/// The best buyer's offer: `"…"` until it's known, `"no buyer"` without one.
pub(crate) fn offer_str(offer: Lazy<u32>) -> String {
    match offer {
        Lazy::Ready(None) => "no buyer".to_string(),
        offer => lazy_price_str(offer),
    }
}

/// The price cell for `key`: its lazily fetched price if it's one of `targets`,
/// else `"—"`, since there is nothing on the market to ask about.
pub(crate) fn target_price_str(prices: &LazyPrices, targets: &PriceTargets, key: &str) -> String {
    if targets.iter().any(|(target, _)| target == key) {
        lazy_price_str(prices.get(key))
    } else {
        plat_str(None)
    }
}

/// The Primes to work towards first: those with a part on the wishlist.
pub(crate) fn pinned_primes(wishlist: &wf_relic::Wishlist) -> HashSet<String> {
    wishlist.iter().map(|key| wf_relic::prime_part(key).prime).collect()
}

/// A relic's market slug by its exact display label (e.g. `"Axi H3"`) — the
/// key the Relics & Plan/Sell tabs' relic-level [`LazyPrices`] uses.
/// Exact-match only, unlike [`RelicIndex::best_match`]'s fuzzy OCR lookup:
/// `display` here always came from a [`RelicInfo`] in `index` in the first
/// place (see `wf_relic::relics::relic_sourced_parts`), so an exact match is
/// enough.
pub(crate) fn relic_slug(index: &RelicIndex, display: &str) -> Option<String> {
    index.all().iter().find(|r| r.display == display).map(|r| r.slug())
}

/// How many of a Prime Part the player owns, for its own grid column. Never
/// renders a bare `0` for an unscanned part — an absent entry means "never
/// scanned" (owned-part counts currently come only from the opt-in OCR
/// scanner, off by default — see issue #78), not "confirmed zero owned"
/// (ADR-0011's never-guess-an-unknown-quantity precedent). Spelling that out
/// as `"not scanned"` rather than a bare `—` is deliberate: a lone dash next
/// to real numbers reads too easily as zero.
pub(crate) fn owned_count_cell(owned: Option<u32>) -> String {
    owned.map(|o| o.to_string()).unwrap_or_else(|| "not scanned".to_string())
}

/// How many of a Prime Part a full build needs, for its own grid column. A
/// plain number — no `x` prefix, since the column header already says
/// "need". `None` means the build-quantity catalogue has no entry for this
/// part (rare; see ADR-0011), not that zero are needed.
pub(crate) fn need_count_cell(need: Option<u32>) -> String {
    need.map(|q| q.to_string()).unwrap_or_else(|| "—".to_string())
}

/// Shown by the Sell/Farm tabs when the tier/status filters leave nothing to
/// render (as opposed to there being no owned relics at all). Returns whether
/// it showed the message, so the caller can `return` in one line.
pub(crate) fn show_if_filtered_empty<T>(ui: &mut egui::Ui, picks: &[T]) -> bool {
    let empty = picks.is_empty();
    if empty {
        ui.label("no relics match the current filter");
    }
    empty
}

/// A tab's search box.
pub(crate) fn search_ui(ui: &mut egui::Ui, text: &mut String) {
    ui.horizontal(|ui| {
        ui.label("Search:");
        ui.text_edit_singleline(text);
    });
}

/// What a tab's search box matches: any text containing it, ignoring case. An
/// empty box matches everything.
pub(crate) struct Search(String);

impl Search {
    pub(crate) fn new(text: &str) -> Self {
        Self(text.trim().to_lowercase())
    }

    pub(crate) fn matches(&self, text: &str) -> bool {
        self.0.is_empty() || text.to_lowercase().contains(&self.0)
    }

    /// While searching, trees are forced open so no match stays hidden inside
    /// a collapsed branch.
    pub(crate) fn force_open(&self) -> Option<bool> {
        (!self.0.is_empty()).then_some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ignores_case_and_surrounding_space() {
        assert!(Search::new("").matches("anything"));
        assert!(Search::new(" axi ").matches("Axi H3"));
        assert!(!Search::new("neo").matches("Axi H3"));
    }

    #[test]
    fn a_price_cell_tells_loading_unlisted_and_priced_apart() {
        assert_eq!(lazy_price_str(Lazy::Ready(Some(7))), "7p");
        assert_eq!(lazy_price_str(Lazy::Ready(None)), "no listing");
        assert_eq!(lazy_price_str(Lazy::Loading), "…");
    }
}

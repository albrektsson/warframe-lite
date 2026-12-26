//! The Parts tab: which owned Prime parts are spare, and whether to sell them
//! or trade them for ducats.

use std::cmp::Reverse;

use crate::*;

/// From this many ducats per platinum on, a part is worth more to Baro Ki'Teer
/// than to a player.
const DUCATS_PER_PLAT: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Verdict {
    Sell,
    Ducats,
    Keep,
    /// Its price isn't known yet.
    Undecided,
    MasteryUnknown,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Self::Sell => "Sell for plat",
            Self::Ducats => "Use for ducats",
            Self::Keep => "Keep to build",
            Self::Undecided => "…",
            Self::MasteryUnknown => "Mastery unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PartSort {
    Platinum,
    DucatsPerPlat,
    Owned,
    Name,
}

/// The tab's controls.
pub(crate) struct PartsView {
    search: String,
    /// `None` for all.
    show: Option<Verdict>,
    /// `None` for every type.
    category: Option<EquipmentCategory>,
    sort: PartSort,
}

impl Default for PartsView {
    fn default() -> Self {
        Self { search: String::new(), show: None, category: None, sort: PartSort::Platinum }
    }
}

/// One owned part.
#[derive(Debug)]
struct PartRow {
    part: PrimePart,
    owned: u32,
    /// How many aren't needed for a build.
    spare: u32,
    price: SellPrice,
    ducats: Option<u32>,
    vaulted: bool,
    verdict: Verdict,
}

impl PartRow {
    /// Ducats per platinum one sells for, if both are known.
    fn efficiency(&self) -> Option<f32> {
        let (offer, ask) = self.price.rank();
        Some(self.ducats? as f32 / offer.or(ask)?.max(1) as f32)
    }
}

/// What to do with a spare part.
fn judge(price: SellPrice, ducats: Option<u32>) -> Verdict {
    let (offer, ask) = price.rank();
    match (offer.or(ask), ducats) {
        (_, None | Some(0)) => Verdict::Sell,
        (None, _) if price.offer == Lazy::Loading || price.ask == Lazy::Loading => Verdict::Undecided,
        (None, _) => Verdict::Ducats,
        (Some(plat), Some(ducats)) if ducats as f32 >= DUCATS_PER_PLAT * plat as f32 => Verdict::Ducats,
        _ => Verdict::Sell,
    }
}

impl PartsView {
    /// Show just `part`, whatever was filtered before.
    pub(crate) fn look_up(&mut self, part: &str) {
        *self = Self { search: part.to_string(), ..Default::default() };
    }

    /// Show every part to sell, best price first.
    pub(crate) fn to_sell() -> Self {
        Self { show: Some(Verdict::Sell), ..Default::default() }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        search_ui(ui, &mut self.search, "Filter by Prime or part");
        category_ui(ui, &mut self.category);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.show, None, "All");
            for verdict in [Verdict::Sell, Verdict::Ducats, Verdict::Keep] {
                ui.selectable_value(&mut self.show, Some(verdict), verdict.label());
            }
            ui.separator();
            ui.label("Sort:");
            choices_ui(
                ui,
                &mut self.sort,
                &[
                    (PartSort::Platinum, "Platinum"),
                    (PartSort::DucatsPerPlat, "Ducats per plat"),
                    (PartSort::Owned, "Most owned"),
                    (PartSort::Name, "A to Z"),
                ],
            );
        });
    }

    fn rows(&self, l: &Loaded, prices: &LazyPrices, offers: &LazyPrices) -> Vec<PartRow> {
        let words = words_of(&self.search);
        let mut rows: Vec<PartRow> = l
            .live
            .owned_parts
            .iter()
            .filter(|(part, owned)| *owned > 0 && names_it(&words, &part.to_string()))
            .filter(|(part, _)| self.category.is_none_or(|c| l.quantities.category_for(&part.prime) == c))
            .map(|(part, owned)| {
                let price = match l.item_slugs.get(&part) {
                    Some(slug) => {
                        let ask = prices.get(&wf_relic::reward_label(&part));
                        l.or_last_known(SellPrice { offer: offers.get(slug), ask }, slug)
                    }
                    None => SellPrice { offer: Lazy::Ready(None), ask: Lazy::Ready(None) },
                };
                let info = l.part_market.get(&part).copied().unwrap_or_default();
                let mastered = l.mastery.set.status(&part.prime);
                let needed = match mastered {
                    Some(true) => 0,
                    Some(false) => l.quantities.get(&part).unwrap_or(1),
                    None => owned,
                };
                let spare = owned.saturating_sub(needed);
                let verdict = match mastered {
                    None => Verdict::MasteryUnknown,
                    Some(_) if spare == 0 => Verdict::Keep,
                    Some(_) => judge(price, info.ducats),
                };
                PartRow { part, owned, spare, price, ducats: info.ducats, vaulted: info.vaulted, verdict }
            })
            .filter(|row| self.show.is_none_or(|verdict| row.verdict == verdict))
            .collect();

        rows.sort_by_key(|row| row.part.to_string());
        match self.sort {
            PartSort::Platinum => rows.sort_by_key(|row| (row.spare == 0, Reverse(row.price.rank()))),
            PartSort::DucatsPerPlat => rows.sort_by(|a, b| {
                let ratio = |row: &PartRow| row.efficiency().unwrap_or(-1.0);
                (a.spare == 0).cmp(&(b.spare == 0)).then(ratio(b).total_cmp(&ratio(a)))
            }),
            PartSort::Owned => rows.sort_by_key(|row| Reverse(row.owned)),
            PartSort::Name => {}
        }
        rows
    }
}

impl BrowseApp {
    pub(crate) fn parts_tab(&mut self, ui: &mut egui::Ui) {
        let Some((rows, targets, scanned)) = self.loaded_or_placeholder(ui, |l| {
            let target = |part: &PrimePart| Some((wf_relic::reward_label(part), l.item_slugs.get(part)?.clone()));
            // Every verdict and order depends on the prices, so all are asked for.
            let targets: PriceTargets = l.live.owned_parts.iter().filter_map(|(part, _)| target(&part)).collect();
            let rows = self.parts.rows(l, &self.part_prices, &self.offers);
            (rows, targets, l.live.owned_parts.iter().next().is_some())
        }) else {
            return;
        };
        self.ensure_lazy_prices(targets, &self.part_prices);

        self.parts.controls(ui);
        ui.add_space(4.0);
        if !scanned {
            ui.label(
                "No Prime parts scanned yet. Use Scan Memory in Settings, or open your Inventory in the game while the \
                 overlay runs.",
            );
            return;
        }
        if rows.is_empty() {
            ui.label("No parts match these filters.");
            return;
        }
        let spare: u32 = rows.iter().map(|row| row.spare).sum();
        let ducats: u32 = rows.iter().map(|row| row.spare * row.ducats.unwrap_or(0)).sum();
        ui.weak(format!("{spare} spare parts here, worth {ducats} ducats"));

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("parts_grid").num_columns(7).striped(true).spacing([24.0, 8.0]).show(ui, |ui| {
                for title in ["part", "you have", "spare", "best offer", "listed from", "ducats", ""] {
                    ui.strong(title);
                }
                ui.end_row();
                for row in &rows {
                    ui.horizontal(|ui| {
                        ui.label(row.part.to_string());
                        if row.vaulted {
                            ui.weak("vaulted");
                        }
                    });
                    ui.label(row.owned.to_string());
                    ui.label(if row.verdict == Verdict::MasteryUnknown { "?".to_string() } else { row.spare.to_string() });
                    ui.label(offer_str(row.price.offer));
                    ui.label(lazy_price_str(row.price.ask));
                    ui.label(row.ducats.map_or("?".to_string(), |ducats| ducats.to_string()));
                    let to_do = matches!(row.verdict, Verdict::Sell | Verdict::Ducats);
                    ui.colored_label(
                        if to_do { ACCENT } else { ui.visuals().weak_text_color() },
                        row.verdict.label(),
                    );
                    ui.end_row();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::now::tests::known;

    fn rows(view: &PartsView, l: &Loaded) -> Vec<PartRow> {
        view.rows(l, &LazyPrices::default(), &LazyPrices::default())
    }

    fn names(view: PartsView) -> Vec<String> {
        rows(&view, &known()).into_iter().map(|row| row.part.to_string()).collect()
    }

    #[test]
    fn only_what_no_build_needs_is_spare() {
        let told: Vec<_> = rows(&PartsView::default(), &known())
            .into_iter()
            .map(|row| (row.part.to_string(), row.owned, row.spare, row.verdict))
            .collect();
        assert_eq!(
            told,
            [
                ("Done Prime Grip".to_string(), 4, 4, Verdict::Sell),
                ("Nova Prime Blueprint".to_string(), 1, 0, Verdict::Keep),
                ("Rhino Prime Chassis".to_string(), 1, 0, Verdict::Keep),
            ]
        );
    }

    #[test]
    fn ducats_win_when_players_pay_little_for_them() {
        let price = |offer, ask| SellPrice { offer: Lazy::Ready(offer), ask: Lazy::Ready(ask) };
        assert_eq!(judge(price(Some(20), Some(25)), Some(100)), Verdict::Sell);
        assert_eq!(judge(price(Some(2), Some(25)), Some(100)), Verdict::Ducats, "nobody pays the asking price");
        assert_eq!(judge(price(None, Some(5)), Some(45)), Verdict::Ducats);
        assert_eq!(judge(price(None, None), Some(15)), Verdict::Ducats);
        assert_eq!(judge(price(None, None), None), Verdict::Sell);
        let loading = SellPrice { offer: Lazy::Loading, ask: Lazy::Loading };
        assert_eq!(judge(loading, Some(15)), Verdict::Undecided);
    }

    #[test]
    fn filters_and_sorts_apply() {
        assert_eq!(names(PartsView::to_sell()), ["Done Prime Grip"]);
        assert_eq!(names(PartsView { search: "nova".to_string(), ..Default::default() }), ["Nova Prime Blueprint"]);
        let keep = PartsView { show: Some(Verdict::Keep), sort: PartSort::Name, ..Default::default() };
        assert_eq!(names(keep), ["Nova Prime Blueprint", "Rhino Prime Chassis"]);
        let melee = PartsView { category: Some(EquipmentCategory::Melee), ..Default::default() };
        assert!(names(melee).is_empty());

        let mut l = known();
        let info = |ducats| PartMarketInfo { ducats: Some(ducats), vaulted: false };
        l.part_market = Arc::new(HashMap::from([(wf_relic::prime_part("Done Prime Grip"), info(45))]));
        assert_eq!(rows(&PartsView::default(), &l)[0].verdict, Verdict::Ducats, "45 ducats for something worth 6p");
    }

    #[test]
    fn unknown_mastery_never_calls_a_part_spare() {
        let mut l = known();
        l.mastery.set = Arc::new(MasterySet::unknown("down"));
        assert!(rows(&PartsView::default(), &l).iter().all(|r| r.spare == 0 && r.verdict == Verdict::MasteryUnknown));
    }
}

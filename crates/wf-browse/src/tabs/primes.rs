//! The Primes tab: what each Prime still needs, how to get it, and which ones
//! to work towards first.

use std::cmp::Reverse;

use egui::collapsing_header::{paint_default_icon, CollapsingState};

use crate::*;

/// Relics named per part before the rest become a count.
const RELICS_SHOWN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Show {
    NotMastered,
    Pinned,
    Mastered,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PrimeSort {
    Closest,
    Cheapest,
    Name,
}

/// The tab's controls.
pub(crate) struct PrimesView {
    search: String,
    show: Show,
    /// `None` for every type.
    category: Option<EquipmentCategory>,
    sort: PrimeSort,
}

impl Default for PrimesView {
    fn default() -> Self {
        Self { search: String::new(), show: Show::NotMastered, category: None, sort: PrimeSort::Closest }
    }
}

/// One Prime in the list.
#[derive(Debug)]
struct PrimeRow {
    prime: String,
    mastered: Option<bool>,
    pinned: bool,
    /// Parts owned in full, and all parts. `None` for a mastered Prime, whose
    /// parts are no longer needed.
    progress: Option<(usize, usize)>,
    missing: Vec<MissingPart>,
}

#[derive(Debug)]
struct MissingPart {
    part: PrimePart,
    /// How many more a build needs.
    short: u32,
    /// Lowest price for one, by the last one known if there's no fresh one.
    price: Lazy<u32>,
    /// Owned relics that drop it, with their copies (0 if only Seen) and
    /// whether it is their rare drop.
    owned_relics: Vec<(String, u32, bool)>,
    /// Relics that drop it but aren't owned.
    other_relics: Vec<String>,
}

impl PrimeRow {
    /// What buying every missing part costs: `Ready(None)` if one isn't for sale.
    fn cost(&self) -> Lazy<u32> {
        let mut total = 0;
        for missing in &self.missing {
            match missing.price {
                Lazy::Ready(Some(plat)) => total += plat * missing.short,
                other => return other,
            }
        }
        Lazy::Ready(Some(total))
    }

    fn summary(&self) -> String {
        if self.mastered == Some(true) {
            return "Mastered".to_string();
        }
        match self.missing.as_slice() {
            [] if self.progress.is_some() => "You have every part. Build it.".to_string(),
            [] => "Not mastered".to_string(),
            missing => {
                let parts: Vec<&str> = missing.iter().map(|m| m.part.part.as_str()).collect();
                format!("Missing {}", parts.join(", "))
            }
        }
    }
}

impl PrimesView {
    /// Show just `prime`, whatever was filtered before.
    pub(crate) fn look_up(&mut self, prime: &str) {
        *self = Self { search: prime.to_string(), show: Show::All, ..Default::default() };
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Filter by Prime or part")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.category, None, "All types");
            for category in CATEGORY_ORDER.into_iter().filter(|c| *c != EquipmentCategory::Other) {
                ui.selectable_value(&mut self.category, Some(category), category.label());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.show, Show::NotMastered, "Not mastered");
            ui.selectable_value(&mut self.show, Show::Pinned, "Pinned");
            ui.selectable_value(&mut self.show, Show::Mastered, "Mastered");
            ui.selectable_value(&mut self.show, Show::All, "All");
            ui.separator();
            ui.label("Sort:");
            ui.selectable_value(&mut self.sort, PrimeSort::Closest, "Closest to done");
            ui.selectable_value(&mut self.sort, PrimeSort::Cheapest, "Cheapest to finish");
            ui.selectable_value(&mut self.sort, PrimeSort::Name, "A to Z");
        });
    }

    /// The Primes of the chosen type, mastered or not. One without known parts
    /// is left out, since it isn't gear to master (the Kavasa Prime collar),
    /// unless no parts could be loaded at all.
    fn of_category<'a>(&self, l: &'a Loaded) -> Vec<&'a MasteryEntry> {
        let built: HashSet<&str> = l.quantities.primes().into_iter().collect();
        l.mastery_rows
            .iter()
            .filter(|e| built.is_empty() || built.contains(e.prime.as_str()))
            .filter(|e| self.category.is_none_or(|category| l.quantities.category_for(&e.prime) == category))
            .collect()
    }

    /// The Primes to list: pinned ones first, then those still to be mastered.
    fn rows(&self, l: &Loaded, prices: &LazyPrices, wishlist: &wf_relic::Wishlist) -> Vec<PrimeRow> {
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(str::to_string).collect();
        let pinned = wf_relic::pinned_primes(wishlist);
        let plans: HashMap<&str, &wf_relic::BomPlan> =
            l.live.bom_plans.iter().map(|plan| (plan.prime.as_str(), plan)).collect();
        let mut rows: Vec<PrimeRow> = self
            .of_category(l)
            .into_iter()
            .filter(|e| match self.show {
                Show::NotMastered => e.mastered != Some(true),
                Show::Pinned => pinned.contains(&e.prime),
                Show::Mastered => e.mastered == Some(true),
                Show::All => true,
            })
            .filter(|e| {
                names_it(&words, &e.prime)
                    || l.quantities.parts_for(&e.prime).iter().any(|(part, _)| {
                        names_it(&words, &format!("{} {part}", e.prime))
                    })
            })
            .map(|e| {
                let plan = plans.get(e.prime.as_str());
                PrimeRow {
                    prime: e.prime.clone(),
                    mastered: e.mastered,
                    pinned: pinned.contains(&e.prime),
                    progress: plan.map(|plan| (plan.covered, plan.covered + plan.gaps.len())),
                    missing: plan.iter().flat_map(|plan| &plan.gaps).map(|gap| missing_part(l, gap, prices)).collect(),
                }
            })
            .collect();
        // `rows` starts out alphabetical, and sorting keeps that among equals.
        match self.sort {
            PrimeSort::Closest => rows.sort_by_key(|row| {
                let to_buy = row.missing.iter().filter(|m| m.owned_relics.is_empty()).count();
                (row.missing.len(), to_buy)
            }),
            PrimeSort::Cheapest => rows.sort_by_key(|row| match row.cost() {
                Lazy::Ready(Some(plat)) => (0, plat),
                _ => (1, 0),
            }),
            PrimeSort::Name => {}
        }
        rows.sort_by_key(|row| (Reverse(row.pinned), row.mastered == Some(true)));
        rows
    }
}

fn missing_part(l: &Loaded, gap: &wf_relic::BomGap, prices: &LazyPrices) -> MissingPart {
    let price = match l.item_slugs.get(&gap.part) {
        Some(slug) => match l.known_ask(prices.get(&wf_relic::reward_label(&gap.part)), slug) {
            Some(plat) => Lazy::Ready(plat),
            None => Lazy::Loading,
        },
        None => Lazy::Ready(None),
    };
    let mut owned_relics = Vec::new();
    let mut other_relics = Vec::new();
    for relic in gap.relics.iter().map(|r| &r.relic_display) {
        match l.live.owned_copies(relic) {
            Some(copies) => {
                let info = l.index.all().iter().find(|r| r.display == *relic);
                let rare = info.is_some_and(|info| wf_relic::is_rare_drop(info, &gap.part));
                owned_relics.push((relic.clone(), copies, rare));
            }
            None => other_relics.push(relic.clone()),
        }
    }
    owned_relics.sort_by_key(|(_, copies, rare)| (*rare, Reverse(*copies)));
    let short = gap.build_quantity.unwrap_or(1).saturating_sub(gap.owned.unwrap_or(0)).max(1);
    MissingPart { part: gap.part.clone(), short, price, owned_relics, other_relics }
}

/// Where to get a missing part.
fn source(missing: &MissingPart) -> String {
    let listed = |names: Vec<String>| {
        let more = names.len().saturating_sub(RELICS_SHOWN);
        let shown = names.into_iter().take(RELICS_SHOWN).collect::<Vec<_>>().join(", ");
        if more > 0 { format!("{shown} and {more} more") } else { shown }
    };
    if !missing.owned_relics.is_empty() {
        let relics = missing.owned_relics.iter().map(|(relic, copies, rare)| {
            let copies = if *copies > 0 { format!(" ×{copies}") } else { String::new() };
            format!("{relic}{copies}{}", if *rare { " (rare drop)" } else { "" })
        });
        format!("Run {}", listed(relics.collect()))
    } else if !missing.other_relics.is_empty() {
        format!("In {}, which you don't have", listed(missing.other_relics.clone()))
    } else {
        "No relic drops it".to_string()
    }
}

/// Pin or unpin a Prime. A pin is kept as the wishlist's parts of that Prime:
/// those still missing, so that rewards are marked by the same list.
fn set_pinned(wishlist: &mut wf_relic::Wishlist, row: &PrimeRow, pinned: bool) {
    if pinned {
        wishlist.extend(row.missing.iter().map(|m| wf_relic::wishlist::key(&m.part)));
    } else {
        wishlist.retain(|key| wf_relic::prime_part(key).prime != row.prime);
    }
}

impl BrowseApp {
    pub(crate) fn primes_tab(&mut self, ui: &mut egui::Ui) {
        let Some((rows, targets, mastered, market, owned_parts)) = self.loaded_or_placeholder(ui, |l| {
            let rows = self.primes.rows(l, &self.part_prices, &self.wishlist);
            let missing = rows.iter().flat_map(|row| &row.missing);
            let targets: HashMap<PrimePart, String> = missing
                .filter_map(|m| Some((m.part.clone(), l.item_slugs.get(&m.part)?.clone())))
                .collect();
            let mastered = mastered_of(self.primes.of_category(l).into_iter());
            (rows, targets, mastered, l.part_market.clone(), l.live.owned_parts.clone())
        }) else {
            return;
        };

        self.primes.controls(ui);
        ui.label(format!("{mastered} mastered"));
        ui.add_space(4.0);
        if rows.is_empty() {
            ui.label(if self.primes.show == Show::Pinned {
                "No pinned Primes match. Pin one, and the Now tab works towards it first."
            } else {
                "No Primes match these filters."
            });
            return;
        }

        // Only what's on screen gets a price, unless the order depends on all.
        let every_price = self.primes.sort == PrimeSort::Cheapest;
        let only_one = rows.len() == 1;
        let mut wanted = PriceTargets::new();
        let mut toggled = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for row in &rows {
                let id = ui.make_persistent_id(("prime", &row.prime, only_one));
                let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, only_one);
                let header = ui.horizontal(|ui| {
                    state.show_toggle_button(ui, paint_default_icon);
                    if ui.link(&row.prime).clicked() {
                        state.toggle(ui);
                    }
                    if let Some((covered, total)) = row.progress {
                        ui.weak(format!("{covered} of {total}"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if row.pinned || !row.missing.is_empty() {
                            let pin = ui.selectable_label(row.pinned, if row.pinned { "Pinned" } else { "Pin" });
                            if pin.clicked() {
                                toggled = Some(row);
                            }
                        }
                        if !row.missing.is_empty() {
                            ui.label(match row.cost() {
                                Lazy::Ready(None) => "not all for sale".to_string(),
                                cost => format!("buy the rest: {}", lazy_price_str(cost)),
                            });
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(row.summary()).truncate());
                        });
                    });
                });
                if every_price || ui.is_rect_visible(header.response.rect) {
                    let target = |m: &MissingPart| Some((wf_relic::reward_label(&m.part), targets.get(&m.part)?.clone()));
                    wanted.extend(row.missing.iter().filter_map(target));
                }
                state.show_body_indented(&header.response, ui, |ui| {
                    if row.missing.is_empty() {
                        spare_parts_ui(ui, &row.prime, &owned_parts);
                        return;
                    }
                    egui::Grid::new(("prime_parts", &row.prime)).num_columns(3).striped(true).show(ui, |ui| {
                        for missing in &row.missing {
                            let count = if missing.short > 1 { format!(" ×{}", missing.short) } else { String::new() };
                            ui.label(format!("{}{count}", missing.part.part));
                            ui.label(source(missing));
                            let vaulted = market.get(&missing.part).is_some_and(|info| info.vaulted);
                            let each = if missing.short > 1 { " each" } else { "" };
                            let price = lazy_price_str(missing.price);
                            ui.label(format!("{price}{each}{}", if vaulted { ", vaulted" } else { "" }));
                            ui.end_row();
                        }
                    });
                });
            }
        });
        self.ensure_lazy_prices(wanted, &self.part_prices);
        if let Some(row) = toggled {
            set_pinned(&mut self.wishlist, row, !row.pinned);
            if let Err(e) = wf_relic::wishlist::save(&self.wishlist) {
                tracing::warn!("saving pinned Primes failed: {e:#}");
            }
        }
    }
}

/// The parts still held for a Prime that needs none.
fn spare_parts_ui(ui: &mut egui::Ui, prime: &str, owned_parts: &OwnedParts) {
    let mut parts: Vec<(String, u32)> = owned_parts
        .iter()
        .filter(|(part, count)| part.prime == prime && *count > 0)
        .map(|(part, count)| (part.part, count))
        .collect();
    parts.sort();
    if parts.is_empty() {
        ui.weak("You have no parts of it.");
    }
    for (part, count) in parts {
        ui.label(format!("{part}: you have {count}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::now::tests::known;

    /// [`known`] with the rows of the mastery browser: Done, Nova and Rhino.
    fn world() -> Loaded {
        let mut l = known();
        l.mastery_rows = wf_relic::mastery_browser(&l.index, &l.mastery.set);
        l
    }

    fn rows(view: &PrimesView, wishlist: &wf_relic::Wishlist) -> Vec<PrimeRow> {
        view.rows(&world(), &LazyPrices::default(), wishlist)
    }

    fn names(view: PrimesView, wishlist: &wf_relic::Wishlist) -> Vec<String> {
        rows(&view, wishlist).into_iter().map(|r| r.prime).collect()
    }

    #[test]
    fn it_opens_on_what_is_left_with_the_closest_first() {
        let none = wf_relic::Wishlist::new();
        assert_eq!(names(PrimesView::default(), &none), ["Rhino Prime", "Nova Prime"]);
        let shown = |show| names(PrimesView { show, ..Default::default() }, &none);
        assert_eq!(shown(Show::Mastered), ["Done Prime"]);
        assert_eq!(shown(Show::All), ["Rhino Prime", "Nova Prime", "Done Prime"]);
        assert!(shown(Show::Pinned).is_empty());
    }

    #[test]
    fn category_and_search_narrow_the_list() {
        let none = wf_relic::Wishlist::new();
        let mut l = world();
        let part = |prime: &str, category| (prime.to_string(), "Systems".to_string(), 1, category);
        l.quantities = Arc::new(PartQuantities::from_entries_with_category_for_test(vec![
            part("Rhino Prime", EquipmentCategory::Warframe),
            part("Nova Prime", EquipmentCategory::Primary),
        ]));
        let view = PrimesView { category: Some(EquipmentCategory::Primary), ..Default::default() };
        let listed: Vec<_> = view.rows(&l, &LazyPrices::default(), &none).into_iter().map(|r| r.prime).collect();
        assert_eq!(listed, ["Nova Prime"]);

        let search = |text: &str| names(PrimesView { search: text.to_string(), ..Default::default() }, &none);
        assert_eq!(search("nova sys"), ["Nova Prime"]);
        assert_eq!(search("chassis"), ["Rhino Prime", "Nova Prime"]);
        assert!(search("mag").is_empty());
    }

    #[test]
    fn what_cannot_be_mastered_is_neither_listed_nor_counted() {
        let mut l = world();
        l.mastery_rows.push(MasteryEntry { prime: "Kavasa Prime".to_string(), mastered: Some(false) });
        let view = PrimesView { show: Show::All, ..Default::default() };
        assert_eq!(view.rows(&l, &LazyPrices::default(), &wf_relic::Wishlist::new()).len(), 3);
        assert_eq!(mastered_of(view.of_category(&l).into_iter()), "1 / 3");
    }

    #[test]
    fn a_missing_part_says_where_to_get_it_and_what_it_costs() {
        let listed = rows(&PrimesView::default(), &wf_relic::Wishlist::new());
        let (rhino, nova) = (&listed[0], &listed[1]);
        assert_eq!((rhino.progress, rhino.summary()), (Some((1, 2)), "Missing Neuroptics".to_string()));
        assert_eq!(source(&rhino.missing[0]), "Run Neo R1 ×5");
        assert_eq!(rhino.cost(), Lazy::Ready(Some(14)));

        let systems = nova.missing.iter().find(|m| m.part.part == "Systems").unwrap();
        assert_eq!(source(systems), "In Axi N9, which you don't have");
        assert_eq!(nova.cost(), Lazy::Ready(None), "its other parts aren't on the market");
    }

    #[test]
    fn pinning_wishes_for_the_missing_parts_and_moves_a_prime_to_the_top() {
        let mut wishlist = wf_relic::Wishlist::from(["Ash Prime Systems".to_string()]);
        let nova = rows(&PrimesView::default(), &wishlist).remove(1);
        set_pinned(&mut wishlist, &nova, true);
        assert!(wishlist.contains("Nova Prime Systems") && !wishlist.contains("Nova Prime Blueprint"));
        assert_eq!(names(PrimesView::default(), &wishlist), ["Nova Prime", "Rhino Prime"]);
        assert_eq!(names(PrimesView { show: Show::Pinned, ..Default::default() }, &wishlist), ["Nova Prime"]);

        set_pinned(&mut wishlist, &nova, false);
        assert_eq!(wishlist, wf_relic::Wishlist::from(["Ash Prime Systems".to_string()]));
    }

    #[test]
    fn looking_a_prime_up_finds_it_whatever_was_filtered() {
        let mut view = PrimesView { show: Show::Pinned, category: Some(EquipmentCategory::Melee), ..Default::default() };
        view.look_up("Done Prime");
        assert_eq!(names(view, &wf_relic::Wishlist::new()), ["Done Prime"]);
    }
}

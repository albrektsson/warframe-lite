//! The Relics tab: what each relic is best used for, and what it can drop.

use std::cmp::Reverse;

use wf_relic::{Goal, OwnedEntry, OwnedRelics, Refinement, RunPick, RunWish, Squad};

use crate::*;

const RELIC_TIERS: [&str; 6] = ["Lith", "Meso", "Neo", "Axi", "Requiem", "Vanguard"];

const REFINEMENTS: [Refinement; 4] =
    [Refinement::Intact, Refinement::Exceptional, Refinement::Flawless, Refinement::Radiant];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Show {
    All,
    ForMastery,
    ForSquads,
    ToSell,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RelicSort {
    Mastery,
    SquadValue,
    SellPrice,
    Owned,
    Name,
}

/// The tab's controls.
pub(crate) struct RelicsView {
    search: String,
    show: Show,
    tier: Option<&'static str>,
    refinement: Option<Refinement>,
    vaulted: Option<bool>,
    /// Also list relics the player has none of.
    unowned_too: bool,
    sort: RelicSort,
}

impl Default for RelicsView {
    fn default() -> Self {
        Self {
            search: String::new(),
            show: Show::All,
            tier: None,
            refinement: None,
            vaulted: None,
            unowned_too: false,
            sort: RelicSort::Mastery,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Run,
    Squad,
    /// Not owned, but it drops something needed.
    Get,
    Sell,
    /// Neither owned nor useful.
    Skip,
    MasteryUnknown,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Self::Run => "Run for mastery",
            Self::Squad => "Save for rad squad",
            Self::Get => "Get one",
            Self::Sell => "Sell",
            Self::Skip => "Nothing you need",
            Self::MasteryUnknown => "Mastery unknown",
        }
    }
}

/// What the tab reads its prices from.
struct RelicPrices<'a> {
    rewards: &'a LazyPrices,
    relics: &'a LazyPrices,
    offers: &'a LazyPrices,
}

/// One relic in the list.
#[derive(Debug)]
struct RelicRow {
    relic: RelicInfo,
    /// Copies in any refinement, 0 if only Seen; `None` if not owned.
    copies: Option<u32>,
    /// What was scanned of it, Intact first.
    entries: Vec<(Refinement, OwnedEntry)>,
    vaulted: bool,
    /// The most promising way to run it among strangers.
    alone: Option<RunPick>,
    /// The same relic in a Radiant squad.
    squad: Option<RunPick>,
    price: SellPrice,
    verdict: Verdict,
}

impl RelicRow {
    fn needed(&self) -> &[PrimePart] {
        self.squad.as_ref().map_or(&[], |pick| &pick.needed)
    }

    fn squad_plat(&self) -> Option<f32> {
        self.squad.as_ref()?.plat
    }

    /// "6 Intact, 1 Radiant".
    fn have(&self) -> String {
        let held: Vec<String> = self
            .entries
            .iter()
            .map(|(refinement, entry)| match &entry.count {
                Some(count) => format!("{} {refinement:?}", count.value),
                None => format!("{refinement:?} seen"),
            })
            .collect();
        let have = if held.is_empty() { "not owned".to_string() } else { held.join(", ") };
        if self.vaulted { format!("{have}, vaulted") } else { have }
    }

    /// Why the verdict is what it is.
    fn why(&self) -> String {
        let parts = any_of(self.needed());
        match (self.verdict, &self.alone, &self.squad) {
            (Verdict::Run, Some(alone), _) => {
                format!("{} chance of a part you need: {parts}", percent(alone.needed_chance))
            }
            (Verdict::Squad, _, Some(squad)) if !squad.needed.is_empty() => {
                format!("{} chance per squad run of a part you need: {parts}", percent(squad.needed_chance))
            }
            (Verdict::Squad, ..) => "Nothing you need, but its rare drop is valuable".to_string(),
            (Verdict::Get, ..) => format!("Drops a part you need: {parts}"),
            (Verdict::Sell, ..) => "Nothing you need".to_string(),
            _ => String::new(),
        }
    }
}

fn is_held(entry: &OwnedEntry) -> bool {
    entry.count.as_ref().map_or(entry.seen, |count| count.value > 0)
}

impl RelicsView {
    /// Show just `relic`, whatever was filtered before.
    pub(crate) fn look_up(&mut self, relic: &str) {
        *self = Self { search: relic.to_string(), unowned_too: true, ..Default::default() };
    }

    /// Show every relic to sell, best price first.
    pub(crate) fn to_sell() -> Self {
        Self { show: Show::ToSell, sort: RelicSort::SellPrice, ..Default::default() }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        search_ui(ui, &mut self.search, "Filter by relic or what it drops");
        ui.horizontal_wrapped(|ui| {
            choices_ui(
                ui,
                &mut self.show,
                &[
                    (Show::All, "All"),
                    (Show::ForMastery, "Has a part you need"),
                    (Show::ForSquads, "For rad squads"),
                    (Show::ToSell, "To sell"),
                ],
            );
            ui.separator();
            choices_ui(ui, &mut self.unowned_too, &[(false, "Owned"), (true, "Every relic")]);
            ui.separator();
            choices_ui(ui, &mut self.vaulted, &[(None, "Any"), (Some(true), "Vaulted"), (Some(false), "Not vaulted")]);
        });
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.tier, None, "All eras");
            for tier in RELIC_TIERS {
                ui.selectable_value(&mut self.tier, Some(tier), tier);
            }
            ui.separator();
            ui.selectable_value(&mut self.refinement, None, "Any refinement");
            for refinement in REFINEMENTS {
                ui.selectable_value(&mut self.refinement, Some(refinement), format!("{refinement:?}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Sort:");
            choices_ui(
                ui,
                &mut self.sort,
                &[
                    (RelicSort::Mastery, "Best for mastery"),
                    (RelicSort::SquadValue, "Rad squad value"),
                    (RelicSort::SellPrice, "Sell price"),
                    (RelicSort::Owned, "Most owned"),
                    (RelicSort::Name, "A to Z"),
                ],
            );
        });
    }

    /// Whether `relic` passes every filter that doesn't depend on its verdict.
    fn lists(&self, l: &Loaded, relic: &RelicInfo, words: &[String]) -> bool {
        let holds = |refinement| {
            l.live.owned_relics.get(&relic.display).and_then(|entries| entries.get(&refinement)).is_some_and(is_held)
        };
        self.tier.is_none_or(|tier| relic.tier == tier)
            && (self.unowned_too || l.live.owned_copies(&relic.display).is_some())
            && self.refinement.is_none_or(holds)
            && self.vaulted.is_none_or(|vaulted| l.vaulted_slugs.contains(&relic.slug()) == vaulted)
            && (names_it(words, &relic.display) || relic.rewards.iter().any(|r| names_it(words, &r.item_name)))
    }

    fn rows(&self, l: &Loaded, prices: &RelicPrices) -> Vec<RelicRow> {
        let words = words_of(&self.search);
        let listed: Vec<&RelicInfo> = l.index.all().iter().filter(|relic| self.lists(l, relic, &words)).collect();

        // One that isn't owned is judged as if there were an Intact copy.
        let mut judged = OwnedRelics::new();
        for relic in &listed {
            match l.live.owned_copies(&relic.display) {
                Some(_) => {
                    judged.insert(relic.display.clone(), l.live.owned_relics[&relic.display].clone());
                }
                None => {
                    wf_relic::mark_seen(&mut judged, &relic.display, Refinement::Intact);
                }
            }
        }
        let reward_prices: HashMap<String, Option<u32>> = listed
            .iter()
            .flat_map(|relic| &relic.rewards)
            .filter_map(|r| Some((r.item_name.clone(), l.reward_price(prices.rewards, &r.item_name)?)))
            .collect();
        let ctx = l.relic_ctx();
        let no_pins = HashSet::new();
        let picks = |squad| {
            let wish = RunWish { tier: None, goal: Goal::Platinum, squad, pinned: &no_pins };
            let mut by_relic: HashMap<String, Vec<RunPick>> = HashMap::new();
            for pick in wf_relic::run_picks(&judged, &reward_prices, &ctx, wish) {
                by_relic.entry(pick.display.clone()).or_default().push(pick);
            }
            by_relic
        };
        let (mut alone, mut squad) = (picks(Squad::Random), picks(Squad::RadiantShare));

        let random_chance = wf_data::config::Recommendations::active().random_chance();
        let mut rows: Vec<RelicRow> = listed
            .into_iter()
            .map(|relic| {
                let copies = l.live.owned_copies(&relic.display);
                let alone = alone
                    .remove(&relic.display)
                    .into_iter()
                    .flatten()
                    .max_by(|a, b| {
                        let to_run = |p: &RunPick| !p.save_for_squad();
                        to_run(a).cmp(&to_run(b)).then(a.needed_chance.total_cmp(&b.needed_chance))
                    });
                let squad = squad.remove(&relic.display).and_then(|picks| picks.into_iter().next());
                let drops_needed = squad.as_ref().is_some_and(|pick| !pick.needed.is_empty());
                let run_alone =
                    alone.as_ref().is_some_and(|p| !p.save_for_squad() && p.needed_chance >= random_chance);
                let verdict = if !l.mastery.set.is_known() {
                    Verdict::MasteryUnknown
                } else {
                    match (drops_needed, copies.is_some()) {
                        (true, true) if run_alone => Verdict::Run,
                        (true, true) => Verdict::Squad,
                        (true, false) => Verdict::Get,
                        (false, true) if wf_relic::has_valuable_rare(relic, &reward_prices) => Verdict::Squad,
                        (false, true) => Verdict::Sell,
                        (false, false) => Verdict::Skip,
                    }
                };
                let slug = relic.slug();
                let price = SellPrice { offer: prices.offers.get(&slug), ask: prices.relics.get(&slug) };
                let mut entries: Vec<_> = l
                    .live
                    .owned_relics
                    .get(&relic.display)
                    .into_iter()
                    .flatten()
                    .filter(|(_, entry)| is_held(entry))
                    .map(|(refinement, entry)| (*refinement, entry.clone()))
                    .collect();
                entries.sort_by_key(|(refinement, _)| *refinement as u8);
                RelicRow {
                    copies,
                    entries,
                    vaulted: l.vaulted_slugs.contains(&slug),
                    alone,
                    squad,
                    price: l.or_last_known(price, &slug),
                    verdict,
                    relic: relic.clone(),
                }
            })
            .filter(|row| match self.show {
                Show::All => true,
                Show::ForMastery => !row.needed().is_empty(),
                Show::ForSquads => row.verdict == Verdict::Squad,
                Show::ToSell => row.verdict == Verdict::Sell,
            })
            .collect();

        rows.sort_by(|a, b| a.relic.display.cmp(&b.relic.display));
        match self.sort {
            RelicSort::Mastery => rows.sort_by_key(|row| {
                let pick = if row.verdict == Verdict::Squad { &row.squad } else { &row.alone };
                let chance = pick.as_ref().map_or(0.0, |pick| pick.needed_chance);
                let plat = pick.as_ref().and_then(|pick| pick.plat).unwrap_or(0.0);
                // As the Now tab ranks them: of similar chances, the one there
                // are more of.
                let (tenths, exact) = ((chance * 10.0).round() as u32, (chance * 1000.0) as u32);
                let best = (Reverse(tenths), Reverse(row.copies), Reverse(exact), Reverse((plat * 10.0) as u32));
                (row.needed().is_empty(), row.verdict, best)
            }),
            RelicSort::SquadValue => {
                rows.sort_by(|a, b| b.squad_plat().unwrap_or(-1.0).total_cmp(&a.squad_plat().unwrap_or(-1.0)))
            }
            RelicSort::SellPrice => rows.sort_by_key(|row| Reverse(row.price.rank())),
            RelicSort::Owned => rows.sort_by_key(|row| Reverse(row.copies)),
            RelicSort::Name => {}
        }
        rows
    }
}

fn drops_ui(ui: &mut egui::Ui, row: &RelicRow, price: impl Fn(&str) -> Lazy<u32>) {
    egui::Grid::new(("relic_drops", &row.relic.display)).num_columns(5).striped(true).show(ui, |ui| {
        for title in ["drops", "", "Intact", "Radiant", "listed from"] {
            ui.strong(title);
        }
        ui.end_row();
        let mut rewards: Vec<_> = row.relic.rewards.iter().collect();
        rewards.sort_by(|a, b| a.intact_chance.total_cmp(&b.intact_chance));
        for reward in rewards {
            ui.horizontal(|ui| {
                rarity_pip(ui, reward);
                ui.label(&reward.item_name);
            });
            let needed = row.needed().contains(&wf_relic::prime_part(&reward.item_name));
            ui.colored_label(ACCENT, if needed { "you need this" } else { "" });
            ui.label(format!("{:.0}%", reward.intact_chance));
            ui.label(format!("{:.0}%", reward.radiant_chance));
            ui.label(lazy_price_str(price(&reward.item_name)));
            ui.end_row();
        }
    });
}

fn refinement_ui(
    ui: &mut egui::Ui,
    row: &RelicRow,
    filter: Option<Refinement>,
    loaded: &Mutex<Option<Loaded>>,
    prices: &LazyPrices,
) {
    use wf_relic::run_pick::{efficient_upgrade, upgrades};

    ui.separator();
    ui.strong("Void Trace advisor");
    let id = ui.scope_id().with(("refine_from", &row.relic.display, filter));
    let first = row.entries.first().map_or(Refinement::Intact, |(r, _)| *r);
    let mut from = ui.data(|d| d.get_temp::<Refinement>(id)).or(filter)
        .filter(|r| row.entries.iter().any(|(held, _)| held == r))
        .unwrap_or(first);
    if row.entries.is_empty() {
        ui.weak("No copy scanned. Comparing upgrades from Intact.");
    } else {
        ui.horizontal(|ui| {
            ui.label("Starting copy");
            for &(r, _) in &row.entries {
                if ui.selectable_value(&mut from, r, format!("{r:?}")).clicked() {
                    ui.data_mut(|d| d.insert_temp(id, r));
                }
            }
        });
    }
    if from == Refinement::Radiant {
        ui.weak("Already Radiant. No further refinement is possible.");
        return;
    }
    let options = {
        let guard = lock_loaded(loaded);
        let Some(l) = guard.as_ref() else { return };
        let rewards = row.relic.rewards.iter().filter_map(|r| {
            Some((r.item_name.clone(), l.reward_price(prices, &r.item_name)?))
        }).collect();
        upgrades(&row.relic, from, &rewards, &l.relic_ctx())
    };
    egui::Grid::new(id.with("options")).striped(true).show(ui, |ui| {
        for title in ["Refinement", "Extra traces", "Rare", "Needed part", "Avg. reward"] {
            ui.strong(title);
        }
        ui.end_row();
        for u in &options {
            ui.label(format!("{:?}", u.refinement));
            ui.label(u.traces.to_string());
            ui.label(percent(u.rare));
            ui.label(u.needed.map_or_else(|| "Unknown".into(), percent));
            ui.label(u.plat.map_or_else(|| "Pending".into(), |p| format!("{p:.2}p")));
            ui.end_row();
        }
    });
    ui.weak("Best gain per trace for one roll of your relic, compared with the starting copy.");
    for (goal, label) in [(Goal::Mastery, "Needed parts"), (Goal::Platinum, "Platinum")] {
        let Some(best) = efficient_upgrade(&options, goal) else { continue };
        let action = if best.traces == 0 {
            format!("keep {from:?} and save your traces")
        } else {
            format!("upgrade to {:?} for {} traces", best.refinement, best.traces)
        };
        ui.label(format!("{label} — {action}"));
    }
    ui.separator();
}

/// What was scanned of a relic. Returns the refinement to forget, if asked to.
fn scanned_ui(ui: &mut egui::Ui, row: &RelicRow) -> Option<Refinement> {
    let mut forget = None;
    for (refinement, entry) in &row.entries {
        ui.horizontal(|ui| {
            match &entry.count {
                Some(count) => {
                    let age = count.age();
                    let text = format!("{} {refinement:?}, scanned {}", count.value, wf_data::cache::format_age(age));
                    let old = age >= wf_relic::STALE_AFTER;
                    ui.label(if old { egui::RichText::new(text).color(STALE_COLOR) } else { text.into() });
                }
                None => {
                    ui.label(format!("{refinement:?}, seen but not counted"));
                }
            }
            let hint = "Used them all up? The game then hides the relic, so no scan can notice. A later scan brings it \
                        back if you have more.";
            if ui.small_button("I have none left").on_hover_text(hint).clicked() {
                forget = Some(*refinement);
            }
        });
    }
    forget
}

impl BrowseApp {
    pub(crate) fn relics_tab(&mut self, ui: &mut egui::Ui) {
        let prices =
            RelicPrices { rewards: &self.reward_prices, relics: &self.relic_prices, offers: &self.offers };
        let Some((rows, targets, scanned)) = self.loaded_or_placeholder(ui, |l| {
            let rows = self.relics.rows(l, &prices);
            let targets: Vec<PriceTargets> = rows.iter().map(|row| l.reward_targets(&row.relic)).collect();
            (rows, targets, !l.live.owned_relics.is_empty())
        }) else {
            return;
        };

        self.relics.controls(ui);
        ui.add_space(4.0);
        if !scanned && !self.relics.unowned_too {
            ui.label(NO_OWNED_RELICS_MSG);
            return;
        }
        if rows.is_empty() {
            ui.label("No relics match these filters.");
            return;
        }
        let copies: u32 = rows.iter().filter_map(|row| row.copies).sum();
        ui.weak(format!("Relics: {}, copies you have: {copies}", rows.len()));

        // Only what's on screen gets a price, unless the order depends on all.
        let sort = self.relics.sort;
        let mut wanted = (PriceTargets::new(), PriceTargets::new());
        let mut forget = None;
        let only_one = rows.len() == 1;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (row, rewards) in rows.iter().zip(targets) {
                let display = &row.relic.display;
                let head = |ui: &mut egui::Ui| {
                    ui.weak(row.have());
                    summary_and_right(ui, &row.why(), |ui| {
                        let color = if matches!(row.verdict, Verdict::Skip | Verdict::MasteryUnknown) {
                            ui.visuals().weak_text_color()
                        } else {
                            ACCENT
                        };
                        ui.colored_label(color, row.verdict.label());
                        ui.label(row.price.short());
                        ui.label(format!("rad squad {}", average(row.squad_plat()))).on_hover_text(
                            "What the best reward is worth on average when four players all open this relic Radiant",
                        );
                    });
                };
                let mut open = false;
                let visible = list_row(ui, ("relic", display), only_one, display, head, |ui| {
                    open = true;
                    drops_ui(ui, row, |name| {
                        if rewards.iter().any(|(target, _)| target == name) {
                            self.reward_prices.get(name)
                        } else {
                            Lazy::Ready(None)
                        }
                    });
                    ui.label(format!("The relic itself is listed from {}.", lazy_price_str(row.price.ask)));
                    refinement_ui(ui, row, self.relics.refinement, &self.loaded, &self.reward_prices);
                    if let Some(refinement) = scanned_ui(ui, row) {
                        forget = Some((display.clone(), refinement));
                    }
                });
                let owned = row.copies.is_some();
                if visible || open || owned && sort == RelicSort::SquadValue {
                    wanted.0.extend(rewards);
                }
                if visible || open || owned && sort == RelicSort::SellPrice {
                    wanted.1.push((row.relic.slug(), row.relic.slug()));
                }
            }
        });
        self.ensure_lazy_prices(wanted.0, &self.reward_prices);
        self.ensure_lazy_prices(wanted.1, &self.relic_prices);
        if let Some((relic, refinement)) = forget {
            let inventory = OwnedInventory::open();
            if let Err(e) = inventory.clear_relic(&relic, refinement) {
                tracing::warn!("could not clear {relic}: {e:#}");
            }
            self.reread_owned_relics(&inventory);
        }
    }

    /// Show what `inventory` holds now, after this window deleted some of it.
    pub(crate) fn reread_owned_relics(&self, inventory: &OwnedInventory) {
        if let Some(l) = lock_loaded(&self.loaded).as_mut() {
            l.live.set_owned_relics(inventory.relics().as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::now::tests::known;

    fn rows(view: &RelicsView, l: &Loaded, offers: &LazyPrices) -> Vec<RelicRow> {
        let none = LazyPrices::default();
        view.rows(l, &RelicPrices { rewards: &none, relics: &none, offers })
    }

    fn names(view: RelicsView) -> Vec<String> {
        names_in(&view, &known())
    }

    fn names_in(view: &RelicsView, l: &Loaded) -> Vec<String> {
        rows(view, l, &LazyPrices::default()).into_iter().map(|row| row.relic.display).collect()
    }

    #[test]
    fn each_relic_says_what_to_do_with_it_and_why() {
        let view = RelicsView { unowned_too: true, ..Default::default() };
        let told: Vec<_> = rows(&view, &known(), &LazyPrices::default())
            .into_iter()
            .map(|row| (row.relic.display.clone(), row.have(), row.verdict, row.why()))
            .collect();
        let told: Vec<_> = told.iter().map(|(a, b, c, d)| (a.as_str(), b.as_str(), *c, d.as_str())).collect();
        assert_eq!(
            told,
            [
                ("Neo R1", "5 Intact", Verdict::Run, "11% chance of a part you need: Rhino Neuroptics"),
                ("Axi N9", "not owned", Verdict::Get, "Drops a part you need: Nova Systems"),
                ("Neo V8", "2 Intact", Verdict::Squad, "Nothing you need, but its rare drop is valuable"),
                ("Axi S2", "3 Intact", Verdict::Sell, "Nothing you need"),
            ]
        );
    }

    #[test]
    fn a_needed_rare_is_for_a_squad_however_many_copies_there_are() {
        let mut l = known();
        l.mastery.set = Arc::new(MasterySet::of_primes_for_test(&["Rhino Prime", "Nova Prime"]));
        let view = RelicsView { search: "v8".to_string(), ..Default::default() };
        wf_relic::apply_confirmed_count(
            &mut l.live.owned_relics,
            "Neo V8",
            Refinement::Intact,
            50,
            wf_relic::Source::MemScan,
        );
        let row = rows(&view, &l, &LazyPrices::default()).remove(0);
        assert_eq!(row.verdict, Verdict::Squad);
        assert_eq!(row.why(), "34% chance per squad run of a part you need: Done Chassis");
    }

    #[test]
    fn filters_combine() {
        let owned = || RelicsView { sort: RelicSort::Name, ..Default::default() };
        assert_eq!(names(owned()), ["Axi S2", "Neo R1", "Neo V8"]);
        assert_eq!(names(RelicsView { tier: Some("Neo"), ..owned() }), ["Neo R1", "Neo V8"]);
        assert_eq!(names(RelicsView { show: Show::ForMastery, unowned_too: true, ..owned() }), ["Axi N9", "Neo R1"]);
        assert_eq!(names(RelicsView { show: Show::ForSquads, ..owned() }), ["Neo V8"]);
        assert_eq!(names(RelicsView { show: Show::ToSell, ..owned() }), ["Axi S2"]);
        assert_eq!(names(RelicsView { search: "rhino".to_string(), ..owned() }), ["Neo R1"]);
        assert!(names(RelicsView { refinement: Some(Refinement::Radiant), ..owned() }).is_empty());
        assert_eq!(names(RelicsView { refinement: Some(Refinement::Intact), ..owned() }).len(), 3);
    }

    #[test]
    fn vaulted_relics_can_be_told_apart() {
        let mut l = known();
        l.vaulted_slugs = Arc::new(HashSet::from(["neo_v8_relic".to_string()]));
        let view = |vaulted| RelicsView { vaulted: Some(vaulted), sort: RelicSort::Name, ..Default::default() };
        assert_eq!(names_in(&view(true), &l), ["Neo V8"]);
        assert_eq!(names_in(&view(false), &l), ["Axi S2", "Neo R1"]);
        assert_eq!(rows(&view(true), &l, &LazyPrices::default())[0].have(), "2 Intact, vaulted");
    }

    #[test]
    fn sorting_by_price_puts_a_buyers_offer_above_a_higher_asking_price() {
        let offers = LazyPrices::of(&[("axi_s2_relic", Some(4)), ("neo_v8_relic", None)]);
        let view = RelicsView { sort: RelicSort::SellPrice, ..Default::default() };
        let listed: Vec<_> = rows(&view, &known(), &offers).into_iter().map(|row| row.relic.display).collect();
        assert_eq!(listed, ["Axi S2", "Neo V8", "Neo R1"]);
        let by_squad = RelicsView { sort: RelicSort::SquadValue, ..Default::default() };
        assert_eq!(names(by_squad)[0], "Neo V8");
        let by_owned = RelicsView { sort: RelicSort::Owned, ..Default::default() };
        assert_eq!(names(by_owned), ["Neo R1", "Axi S2", "Neo V8"]);
    }

    #[test]
    fn unknown_mastery_never_says_to_sell() {
        let mut l = known();
        l.mastery.set = Arc::new(MasterySet::unknown("down"));
        let listed = rows(&RelicsView::default(), &l, &LazyPrices::default());
        assert!(listed.iter().all(|row| row.verdict == Verdict::MasteryUnknown));
        assert!(names_in(&RelicsView::to_sell(), &l).is_empty());
    }
}

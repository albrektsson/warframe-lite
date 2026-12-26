//! The Now tab: which relic to run, which Primes are nearly done and what to
//! sell, without a click; and what to do with anything typed into its search.

use std::cmp::Reverse;

use wf_relic::{Goal, OwnedRelics, RelicContext, RunPick, RunWish, Squad};

use crate::*;

/// Rows in each of the tab's short lists; the full ones are tabs of their own.
const SHORT_LIST: usize = 3;

/// How many of the best-ranked candidates get a fresh price. The rest are
/// ranked by the last price known, if there is one, so opening the window doesn't ask
/// warframe.market about everything the player owns.
const FRESH_PRICES: usize = 6;

/// Search results shown.
const MAX_ANSWERS: usize = 5;

/// A Fissure closing sooner than this is only suggested if no other is open.
const TIME_TO_JOIN_MINUTES: i64 = 5;

const QUICK_MISSIONS: [&str; 4] = ["Capture", "Extermination", "Rescue", "Sabotage"];

/// The tab's controls.
pub(crate) struct NowView {
    search: String,
    /// The Fissure's tier; `None` for any.
    tier: Option<&'static str>,
    goal: Goal,
    squad: Squad,
}

impl Default for NowView {
    fn default() -> Self {
        Self { search: String::new(), tier: None, goal: Goal::Mastery, squad: Squad::Random }
    }
}

/// What the tab reads its prices from.
struct NowPrices<'a> {
    rewards: &'a LazyPrices,
    parts: &'a LazyPrices,
    relics: &'a LazyPrices,
    sets: &'a LazyPrices,
    /// By market slug, unlike the others.
    offers: &'a LazyPrices,
}

/// The fresh prices the tab's rows need, per map in [`NowPrices`].
#[derive(Debug, Default)]
struct Wanted {
    rewards: PriceTargets,
    parts: PriceTargets,
    relics: PriceTargets,
    sets: PriceTargets,
}

/// Everything the tab shows.
struct NowRows {
    /// Every relic that fits the controls, best first.
    picks: Vec<RunPick>,
    /// The best relic to run, unless all are better saved for a squad.
    best: Option<RunPick>,
    /// Mastery was asked for, but no relic helps, so `picks` go by platinum.
    nothing_needed: bool,
    /// What a Radiant share could run instead, while planning a random squad.
    squad_pick: Option<RunPick>,
    fissure: Option<String>,
    finish: Vec<FinishRow>,
    sell: Vec<SellRow>,
    answers: Vec<Answer>,
}

/// An unmastered Prime the player already has parts of.
#[derive(Debug, PartialEq)]
struct FinishRow {
    prime: String,
    missing: Vec<Missing>,
}

#[derive(Debug, PartialEq)]
struct Missing {
    part: PrimePart,
    /// The owned relic most likely to drop it.
    relic: Option<String>,
    /// It is that relic's rare drop, so a job for a squad.
    rare: bool,
}

/// Something to sell: a relic with nothing the player needs, or a mastered
/// Prime's part.
#[derive(Debug, PartialEq)]
struct SellRow {
    name: String,
    count: u32,
    price: SellPrice,
}

/// What to do with one relic, part or Prime.
#[derive(Debug, PartialEq)]
struct Answer {
    name: String,
    verdict: &'static str,
    why: String,
}

/// The loaded data and prices, with the questions the tab asks of them.
struct Now<'a> {
    l: &'a Loaded,
    prices: &'a NowPrices<'a>,
    pinned: HashSet<String>,
    /// Best known price of every reward the owned relics drop.
    reward_prices: HashMap<String, Option<u32>>,
}

impl<'a> Now<'a> {
    fn new(l: &'a Loaded, prices: &'a NowPrices<'a>, wishlist: &wf_relic::Wishlist) -> Self {
        let mut now = Self { l, prices, pinned: wf_relic::pinned_primes(wishlist), reward_prices: HashMap::new() };
        now.reward_prices = l
            .index
            .all()
            .iter()
            .filter(|relic| now.owned().contains_key(&relic.display))
            .flat_map(|relic| &relic.rewards)
            .filter_map(|r| Some((r.item_name.clone(), now.reward_price(&r.item_name)?)))
            .collect();
        now
    }

    fn owned(&self) -> &OwnedRelics {
        &self.l.live.owned_relics
    }

    fn ctx(&self) -> RelicContext<'_> {
        RelicContext {
            index: &self.l.index,
            mastery: &self.l.mastery.set,
            quantities: &self.l.quantities,
            owned_parts: &self.l.live.owned_parts,
        }
    }

    fn slug(&self, part: &PrimePart) -> Option<&'a String> {
        self.l.item_slugs.get(part)
    }

    /// The best known price to sell at, to rank by. `None` if nobody is known
    /// to buy or sell it.
    fn sell_rank(&self, price: SellPrice, slug: &str) -> Option<SellRank> {
        let last = self.l.last_prices.get(slug);
        let offer = match price.offer {
            Lazy::Ready(offer) => offer,
            Lazy::Loading => last.and_then(|last| last.highest_buy),
        };
        let ask = self.l.known_ask(price.ask, slug).flatten();
        (offer.is_some() || ask.is_some()).then_some((offer, ask))
    }

    /// Whether there isn't even an old price to rank by.
    fn never_priced(&self, price: SellPrice, slug: &str) -> bool {
        price.offer == Lazy::Loading && !self.l.last_prices.contains_key(slug)
    }

    fn reward_price(&self, name: &str) -> Option<Option<u32>> {
        match self.slug(&wf_relic::prime_part(name)) {
            Some(slug) => self.l.known_ask(self.prices.rewards.get(name), slug),
            // Nobody can sell what the market doesn't list, but without the
            // item catalogue that isn't known.
            None => (!self.l.item_slugs.is_empty()).then_some(None),
        }
    }

    /// What to fetch so that every reward of `relic` has a fresh price.
    fn reward_targets(&self, relic: &RelicInfo) -> PriceTargets {
        let target = |name: &String| Some((name.clone(), self.slug(&wf_relic::prime_part(name))?.clone()));
        relic.rewards.iter().filter_map(|r| target(&r.item_name)).collect()
    }

    fn part_target(&self, part: &PrimePart) -> Option<(String, String)> {
        Some((wf_relic::reward_label(part), self.slug(part)?.clone()))
    }

    fn relic(&self, display: &str) -> Option<&'a RelicInfo> {
        self.l.index.all().iter().find(|r| r.display == display)
    }

    fn picks(&self, tier: Option<&str>, goal: Goal, squad: Squad) -> Vec<RunPick> {
        let wish = RunWish { tier, goal, squad, pinned: &self.pinned };
        wf_relic::run_picks(self.owned(), &self.reward_prices, &self.ctx(), wish)
    }

    /// `part`, with the owned relic to get it from: one where it isn't the rare
    /// drop if possible, and then the one with the most copies.
    fn missing(&self, part: &PrimePart) -> Missing {
        let best = self
            .l
            .index
            .all()
            .iter()
            .filter(|r| r.rewards.iter().any(|reward| wf_relic::prime_part(&reward.item_name) == *part))
            .filter_map(|r| Some((!wf_relic::is_rare_drop(r, part), self.l.live.owned_copies(&r.display)?, r)))
            .max_by_key(|(common, copies, _)| (*common, *copies));
        Missing {
            part: part.clone(),
            relic: best.map(|(.., relic)| relic.display.clone()),
            rare: best.is_some_and(|(common, ..)| !common),
        }
    }

    fn finish(&self, wanted: &mut Wanted) -> Vec<FinishRow> {
        if !self.l.mastery.set.is_known() {
            return Vec::new();
        }
        let mut rows: Vec<FinishRow> = self
            .l
            .live
            .bom_plans
            .iter()
            .filter(|plan| plan.covered > 0)
            .map(|plan| FinishRow {
                prime: plan.prime.clone(),
                missing: plan
                    .gaps
                    .iter()
                    .map(|gap| self.missing(&gap.part))
                    .collect(),
            })
            .collect();
        rows.sort_by_key(|row| {
            let to_buy = row.missing.iter().filter(|m| m.relic.is_none()).count();
            (row.missing.len(), to_buy, !self.pinned.contains(&row.prime))
        });
        rows.truncate(SHORT_LIST);
        let to_buy = rows.iter().flat_map(|row| &row.missing).filter(|m| m.relic.is_none());
        wanted.parts.extend(to_buy.filter_map(|m| self.part_target(&m.part)));
        rows
    }

    fn sell(&self, wanted: &mut Wanted) -> Vec<SellRow> {
        if !self.l.mastery.set.is_known() {
            return Vec::new();
        }
        let ctx = self.ctx();
        let mut candidates: Vec<(SellRank, SellRow, Option<&RelicInfo>)> = Vec::new();
        for relic in self.l.index.all() {
            let Some(count) = self.l.live.owned_copies(&relic.display).filter(|count| *count > 0) else { continue };
            let slug = relic.slug();
            let price = SellPrice { offer: self.prices.offers.get(&slug), ask: self.prices.relics.get(&slug) };
            if !wf_relic::needed_parts(relic, &ctx).is_empty()
                || wf_relic::has_valuable_rare(relic, &self.reward_prices)
            {
                continue;
            }
            if self.never_priced(price, &slug) {
                wanted.relics.push((slug.clone(), slug.clone()));
            }
            if let Some(rank) = self.sell_rank(price, &slug) {
                candidates.push((rank, SellRow { name: relic.display.clone(), count, price }, Some(relic)));
            }
        }
        for (part, count) in self.l.live.owned_parts.iter().filter(|(_, count)| *count > 0) {
            let label = wf_relic::reward_label(&part);
            let Some(slug) = self.slug(&part).filter(|_| ctx.mastery.is_mastered(&part.prime)) else { continue };
            let price = SellPrice { offer: self.prices.offers.get(slug), ask: self.prices.parts.get(&label) };
            if self.never_priced(price, slug) {
                wanted.parts.push((label, slug.clone()));
            }
            if let Some(rank) = self.sell_rank(price, slug) {
                candidates.push((rank, SellRow { name: part.to_string(), count, price }, None));
            }
        }
        candidates.sort_by(|(a, x, _), (b, y, _)| b.cmp(a).then_with(|| x.name.cmp(&y.name)));
        for (_, row, relic) in candidates.iter().take(FRESH_PRICES) {
            match relic {
                Some(relic) => {
                    wanted.relics.push((relic.slug(), relic.slug()));
                    wanted.rewards.extend(self.reward_targets(relic));
                }
                None => wanted.parts.extend(self.part_target(&wf_relic::prime_part(&row.name))),
            }
        }
        candidates.into_iter().take(SHORT_LIST).map(|(_, row, _)| row).collect()
    }

    /// What to do with whatever `search` names.
    fn answers(&self, search: &str, wanted: &mut Wanted) -> Vec<Answer> {
        let words: Vec<String> = search.to_lowercase().split_whitespace().map(str::to_string).collect();
        if search.trim().len() < 2 {
            return Vec::new();
        }
        enum Hit<'h> {
            Relic(&'h RelicInfo),
            Prime(String),
            Part(PrimePart),
        }
        let quantities = &self.l.quantities;
        let relics = self.l.index.all().iter().map(|r| (r.display.clone(), Hit::Relic(r)));
        let primes = quantities.primes().into_iter().flat_map(|prime| {
            let parts = quantities.parts_for(prime).into_iter().map(|(part, _)| {
                let part = PrimePart { prime: prime.to_string(), part };
                (part.to_string(), Hit::Part(part))
            });
            std::iter::once((prime.to_string(), Hit::Prime(prime.to_string()))).chain(parts)
        });
        let mut hits: Vec<(String, Hit)> =
            relics.chain(primes).filter(|(name, _)| names_it(&words, name)).collect();
        hits.sort_by(|(a, _), (b, _)| (a.len(), a).cmp(&(b.len(), b)));
        hits.truncate(MAX_ANSWERS);
        hits.into_iter()
            .map(|(name, hit)| {
                let (verdict, why) = match hit {
                    Hit::Relic(relic) => self.about_relic(relic, wanted),
                    Hit::Prime(prime) => self.about_prime(&prime, wanted),
                    Hit::Part(part) => self.about_part(&part, wanted),
                };
                Answer { name, verdict, why }
            })
            .collect()
    }

    fn about_relic(&self, relic: &RelicInfo, wanted: &mut Wanted) -> (&'static str, String) {
        let slug = relic.slug();
        wanted.relics.push((slug.clone(), slug.clone()));
        wanted.rewards.extend(self.reward_targets(relic));
        let price = lazy_price_str(self.prices.relics.get(&slug));
        let copies = self.l.live.owned_copies(&relic.display);
        let have = match copies {
            Some(0) => "You have some.".to_string(),
            Some(n) => format!("You have {n}."),
            None => format!("You have none. Relic price: {price}."),
        };
        if !self.l.mastery.set.is_known() {
            return ("Mastery unknown", format!("{have} Relic price: {price}."));
        }
        let needed = wf_relic::needed_parts(relic, &self.ctx());
        if !needed.is_empty() {
            let verdict = if copies.is_some() { "Keep" } else { "Get" };
            return (verdict, format!("Drops {}, which you still need. {have}", any_of(&needed)));
        }
        let prices: HashMap<String, Option<u32>> = relic
            .rewards
            .iter()
            .filter_map(|r| Some((r.item_name.clone(), self.reward_price(&r.item_name)?)))
            .collect();
        if copies.is_none() {
            ("Skip", format!("Nothing you need. {have}"))
        } else if wf_relic::has_valuable_rare(relic, &prices) {
            ("Save for a squad", format!("Nothing you need, but its rare drop is valuable. {have}"))
        } else {
            let price = SellPrice { offer: self.prices.offers.get(&slug), ask: self.prices.relics.get(&slug) };
            ("Sell", format!("Nothing you need. {have} {}.", sell_str(price)))
        }
    }

    fn about_prime(&self, prime: &str, wanted: &mut Wanted) -> (&'static str, String) {
        match self.l.mastery.set.status(prime) {
            None => return ("Mastery unknown", String::new()),
            Some(true) => return ("Done", "Already mastered.".to_string()),
            Some(false) => {}
        }
        let Some(plan) = self.l.live.bom_plans.iter().find(|plan| plan.prime == prime) else {
            return ("Need", "Not mastered yet.".to_string());
        };
        if plan.gaps.is_empty() {
            return ("Build", "You have every part.".to_string());
        }
        let set = PrimePart { prime: prime.to_string(), part: "Set".to_string() };
        if let Some(slug) = self.slug(&set) {
            wanted.sets.push((prime.to_string(), slug.clone()));
        }
        let missing: Vec<&str> = plan.gaps.iter().map(|gap| gap.part.part.as_str()).collect();
        let price = lazy_price_str(self.prices.sets.get(prime));
        ("Need", format!("Missing {}. Whole set: {price}.", missing.join(", ")))
    }

    fn about_part(&self, part: &PrimePart, wanted: &mut Wanted) -> (&'static str, String) {
        let price = match self.part_target(part) {
            Some(target) => {
                let price = lazy_price_str(self.prices.parts.get(&target.0));
                wanted.parts.push(target);
                price
            }
            None => "no listing".to_string(),
        };
        let owned = self.l.live.owned_parts.count(part);
        let have = match owned {
            Some(0) => "You have none.".to_string(),
            Some(n) => format!("You have {n}."),
            None => "Not scanned.".to_string(),
        };
        match self.l.mastery.set.status(&part.prime) {
            None => ("Mastery unknown", format!("{have} Price: {price}.")),
            Some(true) if owned.unwrap_or(0) > 0 => {
                let offer = self.slug(part).map_or(Lazy::Ready(None), |slug| self.prices.offers.get(slug));
                let ask = self.prices.parts.get(&wf_relic::reward_label(part));
                ("Sell", format!("Already mastered. {have} {}.", sell_str(SellPrice { offer, ask })))
            }
            Some(true) => ("Skip", format!("Already mastered. {have}")),
            Some(false) if owned.is_some_and(|n| Some(n) >= self.l.quantities.get(part)) => {
                ("Keep", format!("You need it to build {}. {have}", part.prime))
            }
            Some(false) => {
                let relic = self
                    .l
                    .index
                    .all()
                    .iter()
                    .filter(|r| self.l.live.owned_copies(&r.display).is_some())
                    .find(|r| r.rewards.iter().any(|reward| wf_relic::prime_part(&reward.item_name) == *part));
                match relic {
                    Some(relic) => ("Need", format!("Run {}, or buy it. {have} Price: {price}.", relic.display)),
                    None => ("Need", format!("None of your relics drop it. {have} Price: {price}.")),
                }
            }
        }
    }

    /// The most convenient open Fissure of `tier`.
    fn fissure(&self, tier: &str) -> Option<String> {
        let open = self.l.live.fissures.iter().filter(|f| f.tier == tier && f.active());
        let best = open.min_by_key(|f| {
            let minutes = f.minutes_left();
            (
                minutes < TIME_TO_JOIN_MINUTES,
                f.is_hard || f.is_storm,
                !QUICK_MISSIONS.contains(&f.mission_type.as_str()),
                Reverse(minutes),
            )
        })?;
        let kind = match (best.is_storm, best.is_hard) {
            (true, _) => ", Void Storm",
            (_, true) => ", Steel Path",
            _ => "",
        };
        Some(format!("{}, {}{kind}, {} min left", best.mission_type, best.node, best.minutes_left()))
    }
}

/// What a sale brings, in words.
fn sell_str(price: SellPrice) -> String {
    match price.offer {
        Lazy::Ready(None) => format!("No buyer right now, listed from {}", lazy_price_str(price.ask)),
        offer => format!("Best offer {}", offer_str(offer)),
    }
}

/// Whether every one of `words` starts a word of `name`.
pub(crate) fn names_it(words: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    words.iter().all(|word| name.split_whitespace().any(|part| part.starts_with(word.as_str())))
}

/// "Rhino Chassis, Nova Systems or Ash Blueprint": which parts, leaving out the
/// "Prime" they all share.
fn any_of(parts: &[PrimePart]) -> String {
    let names: Vec<String> = parts.iter().map(|part| part.to_string().replace(" Prime ", " ")).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

fn percent(chance: f32) -> String {
    format!("{:.0}%", chance * 100.0)
}

fn average(plat: Option<f32>) -> String {
    plat.map_or("…".to_string(), |plat| format!("{plat:.0}p"))
}

fn run_name(pick: &RunPick) -> String {
    format!("{} {:?}", pick.display, pick.refinement)
}

/// Why `pick` is the one to run.
fn reason(pick: &RunPick, goal: Goal) -> String {
    let why = if goal == Goal::Mastery && pick.needed_chance > 0.0 {
        let (chance, parts) = (percent(pick.needed_chance), any_of(&pick.needed));
        if pick.for_pinned {
            format!("{chance} chance of {parts}, for a Prime you pinned.")
        } else {
            format!("{chance} chance of a part you need: {parts}.")
        }
    } else {
        format!("Worth {} per run on average.", average(pick.plat))
    };
    let have = match pick.count {
        Some(1) => " You own 1 copy of this relic.".to_string(),
        Some(n) => format!(" You own {n} copies of this relic."),
        None => String::new(),
    };
    let refine = if pick.refine_first { " None are Radiant yet: refine one first (100 traces)." } else { "" };
    format!("{why}{have}{refine}")
}

fn squad_invite(pick: &RunPick) -> String {
    format!("Hosting {} Radiant, 4x same relic, need 3", pick.display)
}

impl NowView {
    #[cfg(test)]
    pub(crate) fn for_test(search: &str, squad: Squad) -> Self {
        Self { search: search.to_string(), squad, ..Default::default() }
    }

    fn rows(&self, now: &Now, wanted: &mut Wanted) -> NowRows {
        let mut picks = now.picks(self.tier, self.goal, self.squad);
        let is_needed = |p: &RunPick| p.needed_chance > 0.0;
        let nothing_needed =
            self.goal == Goal::Mastery && !picks.iter().any(|p| is_needed(p) && !p.save_for_squad);
        let goal = if nothing_needed { Goal::Platinum } else { self.goal };
        if nothing_needed {
            picks = now.picks(self.tier, goal, self.squad);
        }
        let squad_pick = (self.squad == Squad::Random)
            .then(|| now.picks(self.tier, self.goal, Squad::RadiantShare).into_iter().next())
            .flatten();

        // Picking a tier or ranking by platinum asks about specific relics;
        // before that, only the leaders are worth a request.
        let fresh = if self.tier.is_some() || goal == Goal::Platinum && !nothing_needed {
            picks.len()
        } else {
            FRESH_PRICES
        };
        for pick in picks.iter().take(fresh).chain(&squad_pick) {
            wanted.rewards.extend(now.relic(&pick.display).map(|r| now.reward_targets(r)).unwrap_or_default());
        }

        let best = picks.first().filter(|p| !p.save_for_squad).cloned();
        let tier = self.tier.or(best.as_ref().map(|p| wf_relic::tier_of(&p.display)));
        NowRows {
            fissure: tier.map(|tier| match now.fissure(tier) {
                Some(open) => format!("{tier} fissure: {open}"),
                None => format!("No open {tier} fissure found right now"),
            }),
            picks,
            best,
            nothing_needed,
            squad_pick,
            finish: now.finish(wanted),
            sell: now.sell(wanted),
            answers: now.answers(&self.search, wanted),
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.tier, None, "Any fissure");
            for tier in TIERS.into_iter().filter(|tier| *tier != "Requiem") {
                ui.selectable_value(&mut self.tier, Some(tier), tier);
            }
            ui.separator();
            ui.selectable_value(&mut self.goal, Goal::Mastery, "Mastery");
            ui.selectable_value(&mut self.goal, Goal::Platinum, "Platinum");
            ui.separator();
            ui.selectable_value(&mut self.squad, Squad::Random, "Random squad");
            ui.selectable_value(&mut self.squad, Squad::RadiantShare, "4× same Radiant");
        });
    }

    fn run_card(&mut self, ui: &mut egui::Ui, rows: &NowRows) {
        egui::Frame::group(ui.style()).fill(ui.visuals().faint_bg_color).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(fissure) = &rows.fissure {
                ui.weak(fissure);
            }
            let goal = if rows.nothing_needed { Goal::Platinum } else { self.goal };
            match &rows.best {
                Some(best) => {
                    ui.label(egui::RichText::new(format!("Run {}", run_name(best))).size(24.0).color(ACCENT));
                    if rows.nothing_needed {
                        ui.label("Nothing here is worth running for mastery in this squad, so this is the best for platinum.");
                    }
                    ui.label(reason(best, goal));
                    if self.squad == Squad::RadiantShare && ui.button("Copy squad invite").clicked() {
                        ui.ctx().copy_text(squad_invite(best));
                    }
                }
                None if rows.picks.is_empty() => {
                    ui.label(format!("You have no {} relics.", self.tier.unwrap_or("scanned")));
                }
                None => {
                    ui.label(egui::RichText::new("Save your relics").size(24.0).color(ACCENT));
                    ui.label("Everything you have here is better in an organised squad.");
                }
            }
            if let Some(pick) = &rows.squad_pick {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let worth = if self.goal == Goal::Mastery && pick.needed_chance > 0.0 {
                        format!("{} for {}", percent(pick.needed_chance), any_of(&pick.needed))
                    } else {
                        format!("{} per run", average(pick.plat))
                    };
                    ui.label(format!("With an organised squad: {}, {worth}.", run_name(pick)));
                    if ui.button("Plan that run").clicked() {
                        self.squad = Squad::RadiantShare;
                    }
                });
            }
        });
    }
}

fn compare_ui(ui: &mut egui::Ui, picks: &[RunPick]) {
    if picks.len() < 2 {
        return;
    }
    egui::CollapsingHeader::new(format!("Compare all {}", picks.len())).id_salt("now_compare").show(ui, |ui| {
        egui::Grid::new("now_compare_grid").num_columns(5).striped(true).show(ui, |ui| {
            for title in ["relic", "owned", "needed part", "average", ""] {
                ui.strong(title);
            }
            ui.end_row();
            for pick in picks {
                ui.label(run_name(pick));
                ui.label(pick.count.map_or("seen".to_string(), |n| n.to_string()));
                ui.label(percent(pick.needed_chance));
                ui.label(average(pick.plat));
                ui.weak(if pick.save_for_squad {
                    "save for a squad"
                } else if pick.refine_first {
                    "refine first"
                } else {
                    ""
                });
                ui.end_row();
            }
        });
    });
}

/// A section's heading with a link to the tab that has the whole list.
fn section(ui: &mut egui::Ui, title: &str, all: &str, to: Tab, tab: &mut Tab) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(16.0).strong());
        if ui.link(all).clicked() {
            *tab = to;
        }
    });
}

impl BrowseApp {
    pub(crate) fn now_tab(&mut self, ui: &mut egui::Ui) {
        let mut wanted = Wanted::default();
        let prices = NowPrices {
            rewards: &self.reward_prices,
            parts: &self.part_prices,
            relics: &self.relics_plan_relic_prices,
            sets: &self.relics_plan_set_prices,
            offers: &self.offers,
        };
        let Some((rows, unknown, scanned)) = self.loaded_or_placeholder(ui, |l| {
            let now = Now::new(l, &prices, &self.wishlist);
            (self.now.rows(&now, &mut wanted), l.mastery.unknown_because(), !now.owned().is_empty())
        }) else {
            return;
        };
        self.ensure_lazy_prices(wanted.rewards, &self.reward_prices);
        self.ensure_lazy_prices(wanted.parts, &self.part_prices);
        self.ensure_lazy_prices(wanted.relics, &self.relics_plan_relic_prices);
        self.ensure_lazy_prices(wanted.sets, &self.relics_plan_set_prices);

        ui.add(
            egui::TextEdit::singleline(&mut self.now.search)
                .hint_text("Keep, sell or buy? Type a relic, part or Prime")
                .desired_width(f32::INFINITY),
        );
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.now.search.trim().len() >= 2 {
                if rows.answers.is_empty() {
                    ui.label("No relic, part or Prime by that name.");
                }
                for answer in &rows.answers {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&answer.name);
                        ui.colored_label(ACCENT, answer.verdict);
                        ui.label(&answer.why);
                    });
                }
                ui.separator();
            }
            if let Some(why) = unknown {
                ui.colored_label(STALE_COLOR, format!("Your mastery is unknown: {why}. Relics are ranked by platinum."));
            }
            if !scanned {
                ui.label("No relics scanned yet.");
                if ui.button("Scan them on the Home tab").clicked() {
                    self.tab = Tab::Home;
                }
                return;
            }
            self.now.controls(ui);
            self.now.run_card(ui, &rows);
            compare_ui(ui, &rows.picks);

            if !rows.finish.is_empty() {
                section(ui, "Finish", "All Primes", Tab::Primes, &mut self.tab);
            }
            for row in &rows.finish {
                ui.horizontal_wrapped(|ui| {
                    if ui.link(&row.prime).clicked() {
                        self.primes.look_up(&row.prime);
                        self.tab = Tab::Primes;
                    }
                    if row.missing.is_empty() {
                        ui.label("You have every part. Build it.");
                    }
                    for Missing { part, relic, rare } in &row.missing {
                        match relic {
                            Some(relic) if *rare => ui.label(format!("{}: {relic} in a Radiant squad", part.part)),
                            Some(relic) => ui.label(format!("{}: run {relic}", part.part)),
                            None => {
                                let price = self.part_prices.get(&wf_relic::reward_label(part));
                                ui.label(format!("{}: buy, {}", part.part, lazy_price_str(price)))
                            }
                        };
                    }
                });
            }

            if !rows.sell.is_empty() {
                section(ui, "Sell", "All relics", Tab::Sell, &mut self.tab);
            }
            for row in &rows.sell {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(ACCENT, &row.name);
                    ui.label(format!("{}. You have {}.", sell_str(row.price), row.count));
                });
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use wf_relic::{Refinement, Source};

    const FILLER: &str = "Forma Blueprint";

    fn part(name: &str) -> PrimePart {
        wf_relic::prime_part(name)
    }

    /// Three common rewards, two uncommon and one rare, in that order.
    fn relic(display: &str, uncommon: &str, rare: &str) -> RelicInfo {
        let (tier, code) = display.split_once(' ').unwrap();
        let reward = |name: &str, intact_chance, radiant_chance| wf_relic::RelicReward {
            item_name: name.to_string(),
            rarity: String::new(),
            intact_chance,
            radiant_chance,
        };
        RelicInfo {
            tier: tier.to_string(),
            code: code.to_string(),
            display: display.to_string(),
            rewards: vec![
                reward(FILLER, 25.33, 16.67),
                reward(FILLER, 25.33, 16.67),
                reward(FILLER, 25.33, 16.67),
                reward(uncommon, 11.0, 20.0),
                reward(FILLER, 11.0, 20.0),
                reward(rare, 2.0, 10.0),
            ],
        }
    }

    fn fissure(mission_type: &str, until_year: u32, is_hard: bool) -> Fissure {
        Fissure {
            node: "Somewhere".to_string(),
            mission_type: mission_type.to_string(),
            tier: "Neo".to_string(),
            is_hard,
            is_storm: false,
            expiry: format!("{until_year}-01-01T00:00:00Z"),
        }
    }

    /// Owned: five Neo R1 with a needed uncommon, two Neo V8 with nothing
    /// needed but a rare worth 95p, three Axi S2 with nothing at all. Rhino
    /// lacks one part, Nova three. Done Prime is mastered.
    fn loaded(mastery: MasterySet) -> Loaded {
        let index = RelicIndex::new(vec![
            relic("Neo R1", "Rhino Prime Neuroptics Blueprint", "Done Prime Grip"),
            relic("Neo V8", "Done Prime Grip", "Done Prime Chassis Blueprint"),
            relic("Axi S2", "Done Prime Grip", FILLER),
            relic("Axi N9", "Nova Prime Systems Blueprint", FILLER),
        ]);
        let entry = |prime: &str, part: &str| (prime.to_string(), part.to_string(), 1);
        let quantities = PartQuantities::from_entries_for_test(vec![
            entry("Rhino Prime", "Neuroptics"),
            entry("Rhino Prime", "Chassis"),
            entry("Nova Prime", "Systems"),
            entry("Nova Prime", "Chassis"),
            entry("Nova Prime", "Neuroptics"),
            entry("Nova Prime", "Blueprint"),
            entry("Done Prime", "Grip"),
            entry("Done Prime", "Chassis"),
        ]);
        let mut owned = OwnedRelics::new();
        for (display, count) in [("Neo R1", 5), ("Neo V8", 2), ("Axi S2", 3)] {
            wf_relic::apply_confirmed_count(&mut owned, display, Refinement::Intact, count, Source::MemScan);
        }
        let mut parts = wf_relic::OwnedPrimeParts::new();
        for (name, count) in [("Rhino Prime Chassis", 1), ("Nova Prime Blueprint", 1), ("Done Prime Grip", 4)] {
            wf_relic::owned_parts::apply_count(&mut parts, &part(name), count, Source::MemScan);
        }
        let prices = [
            ("Rhino Prime Neuroptics Blueprint", 14),
            ("Nova Prime Systems Blueprint", 22),
            ("Done Prime Chassis Blueprint", 95),
            ("Done Prime Grip", 6),
            ("Neo R1 Relic", 9),
            ("Neo V8 Relic", 12),
            ("Axi S2 Relic", 8),
        ];
        let slug = |name: &str| name.to_lowercase().replace(' ', "_");
        let item_index = ItemIndex::new(
            prices
                .iter()
                .map(|(name, _)| wf_data::items::Item {
                    slug: slug(name),
                    name: name.to_string(),
                    ducats: None,
                    tags: Vec::new(),
                    vaulted: false,
                })
                .collect(),
        );
        let mastery = Mastery { set: Arc::new(mastery), account: None };
        let live = Live::compute(
            Some(&wf_data::cache::Stamped { fetched_at: wf_data::cache::now_unix(), value: owned }),
            &OwnedParts::new(parts, true),
            &Vec::new(),
            &StaticData { index: &index, mastery: &mastery.set, quantities: &quantities, item_index: &item_index },
            &Prices::default(),
            vec![fissure("Defense", 2990, false), fissure("Capture", 2980, false), fissure("Capture", 2990, true)],
        );
        Loaded {
            mastery_rows: Vec::new(),
            mastery,
            live,
            quantities: Arc::new(quantities),
            part_market: Arc::new(HashMap::new()),
            index: Arc::new(index),
            item_slugs: Arc::new(item_slugs(&item_index)),
            last_prices: Arc::new(prices.iter().map(|(name, plat)| (slug(name), listed_at(*plat))).collect()),
            item_index: Arc::new(item_index),
            riven_slug_by_weapon: Arc::new(HashMap::new()),
        }
    }

    /// Listed at `plat`, with no buyer.
    fn listed_at(plat: u32) -> PriceSummary {
        PriceSummary { lowest_sell: Some(plat), ..Default::default() }
    }

    fn rows_of(view: &NowView, l: &Loaded) -> (NowRows, Wanted) {
        let none = LazyPrices::default();
        let prices = NowPrices { rewards: &none, parts: &none, relics: &none, sets: &none, offers: &none };
        let mut wanted = Wanted::default();
        let rows = view.rows(&Now::new(l, &prices, &wf_relic::Wishlist::new()), &mut wanted);
        (rows, wanted)
    }

    pub(crate) fn known() -> Loaded {
        loaded(MasterySet::of_primes_for_test(&["Done Prime"]))
    }

    #[test]
    fn the_best_relic_comes_with_a_reason_and_a_fissure() {
        let (rows, _) = rows_of(&NowView::default(), &known());
        let best = rows.best.unwrap();
        assert_eq!(run_name(&best), "Neo R1 Intact");
        assert_eq!(
            reason(&best, Goal::Mastery),
            "11% chance of a part you need: Rhino Neuroptics. You own 5 copies of this relic."
        );
        let fissure = rows.fissure.unwrap();
        assert!(fissure.starts_with("Neo fissure: Capture, Somewhere, "), "{fissure}");
    }

    #[test]
    fn without_a_needed_part_it_says_so_and_goes_by_platinum() {
        let view = NowView { tier: Some("Axi"), ..Default::default() };
        let (rows, _) = rows_of(&view, &known());
        assert!(rows.nothing_needed);
        assert_eq!(rows.best.unwrap().display, "Axi S2");
        assert_eq!(rows.fissure.unwrap(), "No open Axi fissure found right now");
    }

    #[test]
    fn a_squad_is_offered_its_own_relic_and_invite() {
        let view = NowView { goal: Goal::Platinum, ..Default::default() };
        let (rows, _) = rows_of(&view, &known());
        let pick = rows.squad_pick.unwrap();
        assert_eq!(squad_invite(&pick), "Hosting Neo V8 Radiant, 4x same relic, need 3");
        assert!(pick.refine_first);
        assert_ne!(rows.best.unwrap().display, "Neo V8", "saved for the squad");
    }

    #[test]
    fn finish_lists_the_closest_prime_first_and_how_to_get_what_is_missing() {
        let (rows, _) = rows_of(&NowView::default(), &known());
        assert_eq!(rows.finish.iter().map(|r| r.prime.as_str()).collect::<Vec<_>>(), ["Rhino Prime", "Nova Prime"]);
        let missing = Missing { part: part("Rhino Prime Neuroptics"), relic: Some("Neo R1".to_string()), rare: false };
        assert_eq!(rows.finish[0].missing, [missing]);
        assert!(rows.finish[1].missing.iter().all(|m| m.relic.is_none()));
    }

    #[test]
    fn sell_leaves_out_what_is_needed_or_worth_a_squad() {
        let (rows, wanted) = rows_of(&NowView::default(), &known());
        let names: Vec<_> = rows.sell.iter().map(|r| (r.name.as_str(), r.count)).collect();
        assert_eq!(names, [("Axi S2", 3), ("Done Prime Grip", 4)]);
        assert!(wanted.relics.iter().any(|(slug, _)| slug == "axi_s2_relic"), "{wanted:?}");
    }

    #[test]
    fn sell_puts_a_buyers_offer_above_a_higher_asking_price() {
        let l = known();
        let none = LazyPrices::default();
        let offers = LazyPrices::of(&[("done_prime_grip", Some(3)), ("axi_s2_relic", None)]);
        let prices = NowPrices { rewards: &none, parts: &none, relics: &none, sets: &none, offers: &offers };
        let sell = Now::new(&l, &prices, &wf_relic::Wishlist::new()).sell(&mut Wanted::default());
        assert_eq!(sell.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Done Prime Grip", "Axi S2"]);
        assert_eq!(sell_str(sell[0].price), "Best offer 3p");
        assert_eq!(sell_str(sell[1].price), "No buyer right now, listed from …");
    }

    #[test]
    fn sell_asks_for_a_price_only_where_there_never_was_one() {
        let mut l = known();
        let wanted_relics = |l: &Loaded| rows_of(&NowView::default(), l).1.relics;
        assert!(wanted_relics(&l).iter().all(|(slug, _)| slug == "axi_s2_relic"));
        l.last_prices = Arc::new(HashMap::new());
        assert!(wanted_relics(&l).iter().any(|(slug, _)| slug == "axi_s2_relic"));
        assert!(rows_of(&NowView::default(), &l).0.sell.is_empty());
    }

    #[test]
    fn unknown_mastery_never_suggests_selling_or_finishing() {
        let (rows, _) = rows_of(&NowView::default(), &loaded(MasterySet::unknown("down")));
        assert!(rows.sell.is_empty() && rows.finish.is_empty());
        assert!(rows.nothing_needed && rows.best.is_some());
    }

    #[test]
    fn search_says_what_to_do_with_a_relic_part_or_prime() {
        let l = known();
        for (search, name, verdict) in [
            ("neo r1", "Neo R1", "Keep"),
            ("v8", "Neo V8", "Save for a squad"),
            ("axi s2", "Axi S2", "Sell"),
            ("axi n9", "Axi N9", "Get"),
            ("rhino", "Rhino Prime", "Need"),
            ("RHINO neuro", "Rhino Prime Neuroptics", "Need"),
            ("rhino chassis", "Rhino Prime Chassis", "Keep"),
            ("done", "Done Prime", "Done"),
            ("done grip", "Done Prime Grip", "Sell"),
        ] {
            let view = NowView { search: search.to_string(), ..Default::default() };
            let answer = &rows_of(&view, &l).0.answers[0];
            assert_eq!((answer.name.as_str(), answer.verdict), (name, verdict), "{search}: {}", answer.why);
        }
        let one_letter = NowView { search: "r".to_string(), ..Default::default() };
        assert!(rows_of(&one_letter, &l).0.answers.is_empty());
    }

    #[test]
    fn a_reason_names_every_needed_part() {
        let mut pick = rows_of(&NowView::default(), &known()).0.best.unwrap();
        pick.needed = ["Rhino", "Nova", "Loki"].map(|prime| part(&format!("{prime} Prime Systems"))).into();
        assert_eq!(
            reason(&pick, Goal::Mastery),
            "11% chance of a part you need: Rhino Systems, Nova Systems or Loki Systems. You own 5 copies of this relic."
        );
        pick.needed.truncate(1);
        pick.for_pinned = true;
        assert_eq!(
            reason(&pick, Goal::Mastery),
            "11% chance of Rhino Systems, for a Prime you pinned. You own 5 copies of this relic."
        );
    }

    #[test]
    fn a_fresh_price_replaces_the_last_known_one() {
        let l = known();
        let none = LazyPrices::default();
        let cheap = LazyPrices::of(&[("Done Prime Chassis Blueprint", Some(5))]);
        let prices = NowPrices { rewards: &cheap, parts: &none, relics: &none, sets: &none, offers: &none };
        let rows = NowView::default().rows(&Now::new(&l, &prices, &wf_relic::Wishlist::new()), &mut Wanted::default());
        assert!(rows.sell.iter().any(|r| r.name == "Neo V8"), "its rare is no longer worth a squad");
    }
}

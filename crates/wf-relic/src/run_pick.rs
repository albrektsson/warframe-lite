//! Which owned relic to run next, for mastery or for platinum, alone among
//! strangers or in a squad that all bring the same Radiant relic.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::owned::{OwnedEntry, OwnedRelics, Refinement};
use crate::prime_part::{prime_part, PrimePart};
use crate::relics::{tier_of, unmastered_rewards, RelicContext, RelicInfo, RelicReward};

/// A rare drop worth this much is worth waiting for a squad.
pub const SAVE_FOR_SQUAD_PLAT: u32 = 40;

/// Pinned Primes only decide the pick when a relic has at least this chance of
/// dropping a part for one; below it, any needed part counts.
pub const MIN_PINNED_CHANCE: f32 = 0.10;

/// A needed part less likely than this is one to get with a squad, however many
/// copies there are.
pub const WORTH_A_RANDOM_RUN: f32 = 0.10;

/// Copies to keep of a relic whose rare drop is needed: a Radiant share drops it
/// 34% of the time, so about three runs' worth.
pub const COPIES_FOR_SQUAD: u32 = 3;

/// Players, and so reward rolls to choose from, in a Radiant share.
const SQUAD_SIZE: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    Mastery,
    Platinum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Squad {
    /// Strangers with relics of their own: only the player's own roll counts.
    Random,
    /// A Radiant share: four rolls of the same Radiant relic, best one kept.
    RadiantShare,
}

/// What the player wants from the run.
#[derive(Debug, Clone, Copy)]
pub struct RunWish<'a> {
    /// The Fissure's tier, e.g. "Neo"; `None` for any.
    pub tier: Option<&'a str>,
    pub goal: Goal,
    pub squad: Squad,
    /// Built primes to work towards first, e.g. "Nekros Prime".
    pub pinned: &'a HashSet<String>,
}

/// One relic the player could run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunPick {
    /// Relic label, e.g. "Neo R1".
    pub display: String,
    /// The refinement to run it at.
    pub refinement: Refinement,
    /// Copies owned, or `None` if it has only been Seen. With `refine_first`,
    /// the copies that could be refined.
    pub count: Option<u32>,
    /// None are Radiant yet, but the squad needs one that is.
    pub refine_first: bool,
    /// The parts this pick was ranked by: still needed, and for a pinned Prime
    /// when `for_pinned`.
    pub needed: Vec<PrimePart>,
    pub for_pinned: bool,
    /// Chance, 0 to 1, that the run offers at least one of `needed`.
    pub needed_chance: f32,
    /// Average platinum of the run's most valuable reward. `None` while a
    /// reward's price is still unknown.
    pub plat: Option<f32>,
    /// Better kept for a Radiant share than run among strangers.
    pub squad_reason: Option<SquadReason>,
}

impl RunPick {
    pub fn save_for_squad(&self) -> bool {
        self.squad_reason.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SquadReason {
    ValuableRare(u32),
    NeededRare,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BestReason {
    Mastery { chance: f32, pinned: bool },
    AveragePlat(f32),
}

/// Every owned relic that fits `wish`, best first, with those to save for a
/// squad after all others.
///
/// `prices` maps a reward's item name to its price: `None` is a reward nobody
/// sells, a missing entry one whose price isn't known yet. While mastery is
/// unknown no part counts as needed, so everything is ranked by platinum.
pub fn run_picks(
    owned: &OwnedRelics,
    prices: &HashMap<String, Option<u32>>,
    ctx: &RelicContext,
    wish: RunWish,
) -> Vec<RunPick> {
    if wish.goal == Goal::Mastery && !wish.pinned.is_empty() {
        let picks = ranked(owned, prices, ctx, wish, true);
        if picks.iter().any(|p| !p.save_for_squad() && p.needed_chance >= MIN_PINNED_CHANCE) {
            return picks;
        }
    }
    ranked(owned, prices, ctx, wish, false)
}

/// The Primes to work towards first: those with a part on the wishlist.
pub fn pinned_primes(wishlist: &crate::Wishlist) -> HashSet<String> {
    wishlist.iter().map(|key| prime_part(key).prime).collect()
}

type RelicKey = (String, Refinement);

/// What to do with the relics the game offers to pick from.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PicksInView {
    /// The one to run among strangers, if any is worth more than another.
    pub best: Option<(RelicKey, BestReason)>,
    /// The Radiant one to use up when everyone brings a different one: the least
    /// valuable of those with nothing needed and no valuable rare drop.
    pub spare_rad: Option<(RelicKey, f32)>,
    /// Better kept for a Radiant share.
    pub save_for_squad: HashMap<RelicKey, SquadReason>,
}

/// Judge the relics `in_view` against each other: for mastery, or if none
/// that can be run now has a fair chance of helping with that, for platinum.
pub fn picks_in_view(
    in_view: &[(String, Refinement)],
    owned: &OwnedRelics,
    prices: &HashMap<String, Option<u32>>,
    ctx: &RelicContext,
    pinned: &HashSet<String>,
) -> PicksInView {
    let mut offered = OwnedRelics::new();
    for (code, refinement) in in_view {
        if let Some(entries) = owned.get(code) {
            offered.entry(code.clone()).or_insert_with(|| entries.clone());
        }
        // The game offers it, so the player has it, scanned or not.
        crate::owned::mark_seen(&mut offered, code, *refinement);
    }
    let ranked = |goal| {
        let mut picks = run_picks(&offered, prices, ctx, RunWish { tier: None, goal, squad: Squad::Random, pinned });
        picks.retain(|p| in_view.iter().any(|(code, refinement)| *code == p.display && *refinement == p.refinement));
        picks
    };
    let key = |p: &RunPick| (p.display.clone(), p.refinement);
    let for_mastery = ranked(Goal::Mastery);
    let for_plat = ranked(Goal::Platinum);
    let best = for_mastery
        .iter()
        .find(|p| !p.save_for_squad() && p.needed_chance >= WORTH_A_RANDOM_RUN)
        .map(|p| (key(p), BestReason::Mastery { chance: p.needed_chance, pinned: p.for_pinned }))
        .or_else(|| {
            for_plat.iter().filter(|p| !p.save_for_squad()).find_map(|p| {
                p.plat.filter(|plat| *plat > 0.0).map(|plat| (key(p), BestReason::AveragePlat(plat)))
            })
        });
    let is_spare_rad = |p: &&RunPick| {
        ctx.mastery.is_known()
            && p.refinement == Refinement::Radiant
            && !p.save_for_squad()
            && p.needed.is_empty()
    };
    let spare_rad = for_plat.iter().filter(is_spare_rad)
        .filter_map(|p| Some((key(p), p.plat?)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let save_for_squad = for_mastery.iter().filter_map(|p| Some((key(p), p.squad_reason?))).collect();
    PicksInView { best, spare_rad, save_for_squad }
}

fn ranked(
    owned: &OwnedRelics,
    prices: &HashMap<String, Option<u32>>,
    ctx: &RelicContext,
    wish: RunWish,
    for_pinned: bool,
) -> Vec<RunPick> {
    let mut picks = Vec::new();
    for relic in ctx.index.all() {
        if wish.tier.is_some_and(|tier| tier != tier_of(&relic.display)) {
            continue;
        }
        let Some(entries) = owned.get(&relic.display) else { continue };
        let copies: u32 = entries.values().filter_map(|e| e.count.as_ref().map(|c| c.value)).sum();
        let all_needed = needed_rewards(relic, ctx);
        let needed: Vec<&RelicReward> = all_needed
            .iter()
            .copied()
            .filter(|r| !for_pinned || wish.pinned.contains(&prime_part(&r.item_name).prime))
            .collect();
        for (refinement, count, refine_first) in ways_to_run(entries, wish.squad) {
            let rolls = match wish.squad {
                Squad::Random => 1,
                Squad::RadiantShare => SQUAD_SIZE,
            };
            picks.push(RunPick {
                display: relic.display.clone(),
                refinement,
                count,
                refine_first,
                needed: needed.iter().map(|r| prime_part(&r.item_name)).collect(),
                for_pinned,
                needed_chance: chance_of_any(relic, &needed, refinement, rolls),
                plat: best_of(relic, prices, refinement, rolls),
                squad_reason: match wish.squad {
                    Squad::Random => squad_reason(relic, prices, &all_needed, refinement, copies),
                    Squad::RadiantShare => None,
                },
            });
        }
    }
    picks.sort_by(|a, b| {
        let by_chance = b.needed_chance.total_cmp(&a.needed_chance);
        // Among strangers a run costs a copy, so of similar chances the relic
        // there are more of comes first.
        let by_copies = match wish.squad {
            Squad::Random => tenths(b.needed_chance).cmp(&tenths(a.needed_chance)).then(b.count.cmp(&a.count)),
            Squad::RadiantShare => Ordering::Equal,
        };
        let by_plat = cmp_plat(b.plat, a.plat);
        a.save_for_squad()
            .cmp(&b.save_for_squad())
            .then(match wish.goal {
                Goal::Mastery => by_copies.then(by_chance).then(by_plat),
                Goal::Platinum => by_plat.then(by_chance),
            })
            .then_with(|| a.display.cmp(&b.display))
            .then_with(|| (a.refinement as u8).cmp(&(b.refinement as u8)))
    });
    picks
}

fn tenths(chance: f32) -> i32 {
    (chance * 10.0).round() as i32
}

/// Unknown sorts below every known value.
fn cmp_plat(a: Option<f32>, b: Option<f32>) -> Ordering {
    a.unwrap_or(-1.0).total_cmp(&b.unwrap_or(-1.0))
}

/// The refinements the owned copies can be run at: `(refinement, count,
/// refine_first)`.
fn ways_to_run(entries: &HashMap<Refinement, OwnedEntry>, squad: Squad) -> Vec<(Refinement, Option<u32>, bool)> {
    let held: Vec<(Refinement, Option<u32>)> = entries
        .iter()
        .map(|(refinement, entry)| (*refinement, entry.count.as_ref().map(|c| c.value), entry.seen))
        .filter(|(_, count, seen)| count.map_or(*seen, |n| n > 0))
        .map(|(refinement, count, _)| (refinement, count))
        .collect();
    match squad {
        Squad::Random => held.into_iter().map(|(refinement, count)| (refinement, count, false)).collect(),
        Squad::RadiantShare => {
            if let Some((_, count)) = held.iter().find(|(refinement, _)| *refinement == Refinement::Radiant) {
                return vec![(Refinement::Radiant, *count, false)];
            }
            if held.is_empty() {
                return Vec::new();
            }
            let count: u32 = held.iter().filter_map(|(_, count)| *count).sum();
            vec![(Refinement::Radiant, (count > 0).then_some(count), true)]
        }
    }
}

/// The parts `relic` can drop that the player still needs. Empty while mastery
/// is unknown.
pub fn needed_parts(relic: &RelicInfo, ctx: &RelicContext) -> Vec<PrimePart> {
    needed_rewards(relic, ctx).into_iter().map(|r| prime_part(&r.item_name)).collect()
}

/// Whether `part` is `relic`'s rare drop.
pub fn is_rare_drop(relic: &RelicInfo, part: &PrimePart) -> bool {
    relic.rewards.iter().any(|r| is_rare(r) && prime_part(&r.item_name) == *part)
}

/// Whether `relic`'s rare drop is known to be worth waiting for a squad.
pub fn has_valuable_rare(relic: &RelicInfo, prices: &HashMap<String, Option<u32>>) -> bool {
    valuable_rare(relic, prices).is_some()
}

fn valuable_rare(relic: &RelicInfo, prices: &HashMap<String, Option<u32>>) -> Option<u32> {
    relic.rewards.iter().filter(|r| is_rare(r)).filter_map(|r| price_of(r, prices))
        .find(|price| *price >= SAVE_FOR_SQUAD_PLAT)
}

/// Rewards for a Prime still to be mastered, less the parts the player already
/// has enough of. A part with an unknown count is still needed.
fn needed_rewards<'a>(relic: &'a RelicInfo, ctx: &'a RelicContext) -> Vec<&'a RelicReward> {
    if !ctx.mastery.is_known() {
        return Vec::new();
    }
    unmastered_rewards(relic, ctx.mastery)
        .filter(|r| {
            let part = prime_part(&r.item_name);
            match (ctx.owned_parts.count(&part), ctx.quantities.get(&part)) {
                (Some(owned), Some(quantity)) => owned < quantity,
                _ => true,
            }
        })
        .collect()
}

/// A reward's drop chance in percent. The tables carry Intact and Radiant; the
/// two between are the game's fixed chances for the reward's rarity, which its
/// Intact chance gives away.
fn chance(reward: &RelicReward, refinement: Refinement) -> f32 {
    let (exceptional, flawless) = match reward.intact_chance {
        c if c > 18.0 => (23.33, 20.0),
        c if c > 6.0 => (13.0, 17.0),
        _ => (4.0, 6.0),
    };
    match refinement {
        Refinement::Intact => reward.intact_chance,
        Refinement::Exceptional => exceptional,
        Refinement::Flawless => flawless,
        Refinement::Radiant => reward.radiant_chance,
    }
}

fn is_rare(reward: &RelicReward) -> bool {
    reward.intact_chance <= 6.0
}

/// The chance that at least one of `rolls` lands on one of `wanted`.
fn chance_of_any(relic: &RelicInfo, wanted: &[&RelicReward], refinement: Refinement, rolls: i32) -> f32 {
    let total: f32 = relic.rewards.iter().map(|r| chance(r, refinement)).sum();
    if total <= 0.0 {
        return 0.0;
    }
    let one_roll = wanted.iter().map(|r| chance(r, refinement)).sum::<f32>() / total;
    1.0 - (1.0 - one_roll.min(1.0)).powi(rolls)
}

fn price_of(reward: &RelicReward, prices: &HashMap<String, Option<u32>>) -> Option<u32> {
    if crate::untradable_label(&reward.item_name).is_some() {
        return Some(0);
    }
    prices.get(&reward.item_name).map(|price| price.unwrap_or(0))
}

/// The average value of the most valuable of `rolls` rewards.
fn best_of(
    relic: &RelicInfo,
    prices: &HashMap<String, Option<u32>>,
    refinement: Refinement,
    rolls: i32,
) -> Option<f32> {
    let mut rewards: Vec<(u32, f32)> =
        relic.rewards.iter().map(|r| Some((price_of(r, prices)?, chance(r, refinement)))).collect::<Option<_>>()?;
    rewards.sort_by_key(|(price, _)| *price);
    let total: f32 = rewards.iter().map(|(_, chance)| chance).sum();
    if total <= 0.0 {
        return None;
    }
    let (mut value, mut at_most) = (0.0, 0.0_f32);
    for (price, chance) in rewards {
        let below = at_most;
        at_most += chance / total;
        value += price as f32 * (at_most.powi(rolls) - below.powi(rolls));
    }
    Some(value)
}

/// The best single roll for one missing part and a Radiant share of the same relic.
#[derive(Debug, Clone)]
pub struct PartRun {
    pub relic: String,
    pub refinement: Refinement,
    pub copies: Option<u32>,
    pub chance: f32,
    pub share_chance: f32,
}

pub fn best_part_run<'a>(
    part: &PrimePart,
    index: &crate::RelicIndex,
    owned: &OwnedRelics,
    sources: impl Iterator<Item = &'a str>,
) -> Option<PartRun> {
    let mut best: Option<PartRun> = None;
    for code in sources {
        let Some(entries) = owned.get(code) else { continue };
        let Some(relic) = index.all().iter().find(|r| r.display == code) else { continue };
        let wanted: Vec<_> = relic.rewards.iter().filter(|r| prime_part(&r.item_name) == *part).collect();
        for (refinement, copies, _) in ways_to_run(entries, Squad::Random) {
            let chance = chance_of_any(relic, &wanted, refinement, 1);
            if chance <= 0.0 {
                continue;
            }
            if let Some(current) = &best {
                let order = chance.total_cmp(&current.chance)
                    .then(copies.cmp(&current.copies))
                    .then((current.refinement as u8).cmp(&(refinement as u8)));
                if !order.is_gt() {
                    continue;
                }
            }
            best = Some(PartRun {
                relic: code.to_string(),
                refinement,
                copies,
                chance,
                share_chance: chance_of_any(relic, &wanted, Refinement::Radiant, SQUAD_SIZE),
            });
        }
    }
    best
}

/// One possible refinement of a single copy. All odds are for one roll.
#[derive(Clone, Copy, Debug)]
pub struct Upgrade {
    pub refinement: Refinement,
    pub traces: u32,
    pub rare: f32,
    pub needed: Option<f32>,
    pub plat: Option<f32>,
}

impl Refinement {
    fn traces(self) -> u32 {
        match self {
            Self::Intact => 0,
            Self::Exceptional => 25,
            Self::Flawless => 50,
            Self::Radiant => 100,
        }
    }
}

/// The current copy first, followed by each reachable upgrade.
pub fn upgrades(
    relic: &RelicInfo,
    from: Refinement,
    prices: &HashMap<String, Option<u32>>,
    ctx: &RelicContext,
) -> Vec<Upgrade> {
    use Refinement::*;
    let needed = needed_rewards(relic, ctx);
    let rare: Vec<_> = relic.rewards.iter().filter(|r| is_rare(r)).collect();
    [Intact, Exceptional, Flawless, Radiant].into_iter()
        .filter(|r| r.traces() >= from.traces())
        .map(|refinement| Upgrade {
            refinement,
            traces: refinement.traces() - from.traces(),
            rare: chance_of_any(relic, &rare, refinement, 1),
            needed: ctx.mastery.is_known().then(|| chance_of_any(relic, &needed, refinement, 1)),
            plat: best_of(relic, prices, refinement, 1),
        })
        .collect()
}

/// Maximize the gain over the current copy per trace. Keep the cheaper
/// refinement on ties and spend nothing when there is no improvement.
pub fn efficient_upgrade(options: &[Upgrade], goal: Goal) -> Option<Upgrade> {
    let value = |u: &Upgrade| match goal {
        Goal::Mastery => u.needed,
        Goal::Platinum => u.plat,
    };
    let mut best = *options.first()?;
    let base = value(&best)?;
    let mut rate = 0.0;
    for option in &options[1..] {
        let gain = (value(option)? - base) / option.traces as f32;
        if gain > rate + 1e-6 {
            rate = gain;
            best = *option;
        }
    }
    Some(best)
}

/// Whether running this copy among strangers wastes it: its rare drop is
/// valuable, or it is needed and this copy is Radiant already or one of the last
/// `copies`.
fn squad_reason(
    relic: &RelicInfo,
    prices: &HashMap<String, Option<u32>>,
    needed: &[&RelicReward],
    refinement: Refinement,
    copies: u32,
) -> Option<SquadReason> {
    if let Some(plat) = valuable_rare(relic, prices) {
        return Some(SquadReason::ValuableRare(plat));
    }
    let scarce = (1..=COPIES_FOR_SQUAD).contains(&copies);
    ((refinement == Refinement::Radiant || scarce) && needed.iter().any(|r| is_rare(r)))
        .then_some(SquadReason::NeededRare)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owned::{apply_confirmed_count, mark_seen, Source};
    use crate::{MasterySet, OwnedParts, OwnedPrimeParts, PartQuantities, RelicIndex};

    /// Three common rewards, two uncommon and one rare, in that order.
    fn relic(display: &str, rewards: [&str; 6]) -> RelicInfo {
        let (tier, code) = display.split_once(' ').unwrap();
        let chances = [(25.33, 16.67), (25.33, 16.67), (25.33, 16.67), (11.0, 20.0), (11.0, 20.0), (2.0, 10.0)];
        RelicInfo {
            tier: tier.into(),
            code: code.into(),
            display: display.into(),
            rewards: rewards
                .iter()
                .zip(chances)
                .map(|(name, (intact_chance, radiant_chance))| RelicReward {
                    item_name: name.to_string(),
                    rarity: String::new(),
                    intact_chance,
                    radiant_chance,
                })
                .collect(),
        }
    }

    const FILLER: &str = "Forma Blueprint";

    struct World {
        index: RelicIndex,
        mastery: MasterySet,
        quantities: PartQuantities,
        parts: OwnedParts,
        owned: OwnedRelics,
        prices: HashMap<String, Option<u32>>,
        pinned: HashSet<String>,
    }

    impl World {
        /// R1 has a needed uncommon and rare, K2 only a needed rare, and V8
        /// nothing needed but a rare worth 95p. "Done Prime" is mastered.
        fn new() -> Self {
            let index = RelicIndex::new(vec![
                relic("Neo R1", [FILLER, FILLER, "Done Prime Grip", "Rhino Prime Neuroptics Blueprint", "Done Prime Grip", "Nova Prime Systems Blueprint"]),
                relic("Neo K2", [FILLER, FILLER, "Done Prime Grip", "Done Prime Grip", "Done Prime Grip", "Nekros Prime Systems Blueprint"]),
                relic("Neo V8", [FILLER, FILLER, FILLER, "Done Prime Grip", "Done Prime Grip", "Done Prime Chassis Blueprint"]),
                relic("Axi S2", [FILLER, FILLER, FILLER, FILLER, FILLER, "Done Prime Grip"]),
            ]);
            let part = |prime: &str, part: &str| (prime.to_string(), part.to_string(), 1);
            let mut world = Self {
                index,
                mastery: MasterySet::of_primes_for_test(&["Done Prime"]),
                quantities: PartQuantities::from_entries_for_test(vec![
                    part("Rhino Prime", "Neuroptics"),
                    part("Nova Prime", "Systems"),
                    part("Nekros Prime", "Systems"),
                ]),
                parts: OwnedParts::new(OwnedPrimeParts::default(), false),
                owned: OwnedRelics::default(),
                prices: [
                    ("Done Prime Grip", 2),
                    ("Rhino Prime Neuroptics Blueprint", 14),
                    ("Nova Prime Systems Blueprint", 22),
                    ("Nekros Prime Systems Blueprint", 35),
                    ("Done Prime Chassis Blueprint", 95),
                ]
                .map(|(name, plat)| (name.to_string(), Some(plat)))
                .into(),
                pinned: HashSet::new(),
            };
            world.own("Neo R1", Refinement::Intact, 5);
            world.own("Neo K2", Refinement::Intact, 3);
            world.own("Neo V8", Refinement::Radiant, 4);
            world.own("Axi S2", Refinement::Intact, 9);
            world
        }

        fn own(&mut self, code: &str, refinement: Refinement, n: u32) {
            apply_confirmed_count(&mut self.owned, code, refinement, n, Source::MemScan);
        }

        fn picks(&self, tier: Option<&str>, goal: Goal, squad: Squad) -> Vec<RunPick> {
            let ctx = RelicContext {
                index: &self.index,
                mastery: &self.mastery,
                quantities: &self.quantities,
                owned_parts: &self.parts,
            };
            run_picks(&self.owned, &self.prices, &ctx, RunWish { tier, goal, squad, pinned: &self.pinned })
        }

        fn neo(&self, goal: Goal, squad: Squad) -> Vec<RunPick> {
            self.picks(Some("Neo"), goal, squad)
        }
    }

    impl World {
        fn recommendations(&self, codes: &[&str]) -> PicksInView {
            let ctx = RelicContext {
                index: &self.index,
                mastery: &self.mastery,
                quantities: &self.quantities,
                owned_parts: &self.parts,
            };
            let view: Vec<_> = codes
                .iter()
                .map(|code| (code.to_string(), if *code == "Neo V8" { Refinement::Radiant } else { Refinement::Intact }))
                .collect();
            picks_in_view(&view, &self.owned, &self.prices, &ctx, &self.pinned)
        }

        fn in_view(&self, codes: &[&str]) -> (Option<String>, Vec<String>) {
            let picks = self.recommendations(codes);
            let mut save: Vec<_> = picks.save_for_squad.into_keys().map(|(code, _)| code).collect();
            save.sort();
            (picks.best.map(|((code, _), _)| code), save)
        }
    }

    #[test]
    fn explanations_use_the_rewards_that_decided_the_pick() {
        let mut world = World::new();
        let view = ["Neo V8", "Neo K2", "Neo R1"];
        let picks = world.recommendations(&view);
        let chance = |picks: &PicksInView, expected_pinned| {
            let Some((_, BestReason::Mastery { chance, pinned })) = picks.best.as_ref() else {
                panic!("expected a mastery pick");
            };
            assert_eq!(*pinned, expected_pinned);
            *chance
        };
        assert!(near(chance(&picks, false), 0.13));
        assert_eq!(picks.save_for_squad[&("Neo V8".into(), Refinement::Radiant)], SquadReason::ValuableRare(95));
        assert_eq!(picks.save_for_squad[&("Neo K2".into(), Refinement::Intact)], SquadReason::NeededRare);
        world.pinned.insert("Rhino Prime".into());
        assert!(near(chance(&world.recommendations(&view), true), 0.11));
        world.mastery = MasterySet::unknown("offline");
        let picks = world.recommendations(&["Axi S2"]);
        assert!(matches!(picks.best, Some((_, BestReason::AveragePlat(plat))) if near(plat, 0.04)));
        assert!(picks.spare_rad.is_none());
    }

    #[test]
    fn of_the_relics_in_view_one_is_best_and_scarce_ones_are_saved() {
        let world = World::new();
        let saved = vec!["Neo K2".to_string(), "Neo V8".to_string()];
        assert_eq!(world.in_view(&["Neo V8", "Neo K2", "Neo R1"]), (Some("Neo R1".into()), saved.clone()));
        assert_eq!(world.in_view(&["Neo V8", "Neo K2"]), (None, saved), "nothing to spend among strangers");
    }

    #[test]
    fn relics_in_view_without_a_needed_part_go_by_platinum() {
        let mut world = World::new();
        assert_eq!(world.in_view(&["Axi S2"]).0.unwrap(), "Axi S2");
        world.prices.clear();
        assert_eq!(world.in_view(&["Axi S2"]).0, None, "nothing known to go by");
    }

    #[test]
    fn a_slim_chance_of_a_needed_part_does_not_beat_platinum() {
        let mut world = World::new();
        world.own("Neo K2", Refinement::Intact, COPIES_FOR_SQUAD + 1);
        world.prices.insert("Done Prime Grip".into(), Some(30));
        world.index = RelicIndex::new(vec![
            relic("Neo K2", [FILLER, FILLER, FILLER, FILLER, FILLER, "Nekros Prime Systems Blueprint"]),
            relic("Axi S2", [FILLER, FILLER, FILLER, FILLER, "Done Prime Grip", FILLER]),
        ]);
        assert_eq!(world.in_view(&["Neo K2", "Axi S2"]), (Some("Axi S2".into()), vec![]));
    }

    #[test]
    fn the_spare_rad_is_the_least_valuable_radiant_with_nothing_needed() {
        let mut world = World::new();
        world.index = RelicIndex::new(vec![
            relic("Neo A1", [FILLER, FILLER, FILLER, FILLER, "Done Prime Grip", FILLER]),
            relic("Neo B2", ["Done Prime Grip", FILLER, FILLER, FILLER, "Done Prime Grip", FILLER]),
            relic("Neo C3", [FILLER, FILLER, FILLER, "Rhino Prime Neuroptics Blueprint", FILLER, FILLER]),
            relic("Neo D4", [FILLER, FILLER, FILLER, FILLER, FILLER, "Done Prime Chassis Blueprint"]),
            relic("Neo E5", [FILLER, FILLER, FILLER, FILLER, FILLER, "Done Prime Grip"]),
        ]);
        world.pinned.insert("Rhino Prime".into());
        let spare = |world: &World, view: &[(&str, Refinement)]| {
            let ctx = RelicContext {
                index: &world.index,
                mastery: &world.mastery,
                quantities: &world.quantities,
                owned_parts: &world.parts,
            };
            let view: Vec<_> = view.iter().map(|(code, refinement)| (code.to_string(), *refinement)).collect();
            picks_in_view(&view, &world.owned, &world.prices, &ctx, &world.pinned).spare_rad.map(|((code, _), _)| code)
        };
        use Refinement::{Intact, Radiant};
        let view =
            [("Neo B2", Radiant), ("Neo A1", Radiant), ("Neo C3", Radiant), ("Neo D4", Radiant), ("Neo E5", Intact)];
        assert_eq!(spare(&world, &view).unwrap(), "Neo A1");
        assert_eq!(spare(&world, &view[2..]), None, "needed, valuable, and not Radiant");

        world.mastery = MasterySet::unknown("no account id");
        assert_eq!(spare(&world, &view), None, "any of them might be needed");
        world.mastery = MasterySet::of_primes_for_test(&["Done Prime"]);
        world.prices.clear();
        assert_eq!(spare(&world, &view), None, "nothing known to go by");
    }

    #[test]
    fn a_relic_in_view_counts_even_if_it_was_never_scanned() {
        let mut world = World::new();
        world.owned.clear();
        assert_eq!(world.in_view(&["Neo R1", "Axi S2"]).0.unwrap(), "Neo R1");
    }

    fn advice(world: &World, from: Refinement) -> Vec<Upgrade> {
        let ctx = RelicContext {
            index: &world.index,
            mastery: &world.mastery,
            quantities: &world.quantities,
            owned_parts: &world.parts,
        };
        upgrades(&world.index.all()[0], from, &world.prices, &ctx)
    }

    #[test]
    fn upgrading_only_costs_the_difference_and_never_downgrades() {
        use Refinement::*;
        let world = World::new();
        for (from, costs) in [
            (Intact, vec![0, 25, 50, 100]),
            (Exceptional, vec![0, 25, 75]),
            (Flawless, vec![0, 50]),
            (Radiant, vec![0]),
        ] {
            let options = advice(&world, from);
            assert_eq!(options[0].refinement, from);
            assert_eq!(options.iter().map(|u| u.traces).collect::<Vec<_>>(), costs);
        }
        for (u, rare) in advice(&world, Intact).iter().zip([0.02, 0.04, 0.06, 0.10]) {
            assert!(near(u.rare, rare));
        }
    }

    #[test]
    fn a_needed_common_and_valuable_rare_favor_different_refinements() {
        use Refinement::*;
        let mut world = World::new();
        world.index = RelicIndex::new(vec![relic("Neo A1", [
            "Rhino Prime Neuroptics Blueprint", FILLER, FILLER, FILLER, FILLER, "Done Prime Chassis Blueprint",
        ])]);
        let options = advice(&world, Intact);
        assert_eq!(efficient_upgrade(&options, Goal::Mastery).unwrap().refinement, Intact);
        let best = efficient_upgrade(&options, Goal::Platinum).unwrap();
        assert!(best.traces > 0);
        assert!(best.plat > options[0].plat);
        world.prices.clear();
        world.mastery = MasterySet::unknown("offline");
        let options = advice(&world, Intact);
        assert!(efficient_upgrade(&options, Goal::Mastery).is_none());
        assert!(efficient_upgrade(&options, Goal::Platinum).is_none());
    }

    #[test]
    fn efficiency_compares_gain_per_trace_and_prefers_cheaper_ties() {
        let mut options = advice(&World::new(), Refinement::Intact);
        for (u, plat) in options.iter_mut().zip([10., 12., 14., 17.]) {
            u.plat = Some(plat);
        }
        assert_eq!(efficient_upgrade(&options, Goal::Platinum).unwrap().traces, 25);
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.002
    }

    #[test]
    fn mastery_among_strangers_goes_by_the_chance_of_a_needed_part() {
        let picks = World::new().neo(Goal::Mastery, Squad::Random);
        assert_eq!(picks[0].display, "Neo R1");
        assert!(near(picks[0].needed_chance, 0.13), "{}", picks[0].needed_chance);
        assert_eq!(picks[0].needed.len(), 2);
        assert_eq!(picks[0].count, Some(5));
    }

    #[test]
    fn only_the_fissures_tier_is_listed() {
        let world = World::new();
        assert!(world.neo(Goal::Mastery, Squad::Random).iter().all(|p| p.display.starts_with("Neo")));
        assert_eq!(world.picks(None, Goal::Mastery, Squad::Random).len(), 4);
    }

    #[test]
    fn a_radiant_share_takes_a_rare_from_10_to_34_percent() {
        let picks = World::new().neo(Goal::Mastery, Squad::RadiantShare);
        let k2 = picks.iter().find(|p| p.display == "Neo K2").unwrap();
        assert!(near(k2.needed_chance, 0.344), "{}", k2.needed_chance);
        assert!(near(picks[0].needed_chance, 0.76), "{}", picks[0].needed_chance);
    }

    #[test]
    fn platinum_in_a_radiant_share_goes_to_the_most_valuable_rare() {
        let picks = World::new().neo(Goal::Platinum, Squad::RadiantShare);
        assert_eq!(picks[0].display, "Neo V8");
        // 95p if any of four rolls is the rare, else 2p unless all are Forma.
        let expected = 95.0 * 0.3439 + 2.0 * (0.9_f32.powi(4) - 0.5_f32.powi(4));
        assert!((picks[0].plat.unwrap() - expected).abs() < 0.05, "{:?}", picks[0].plat);
    }

    #[test]
    fn one_roll_is_worth_the_plain_expected_value() {
        let world = World::new();
        let v8 = world.neo(Goal::Platinum, Squad::Random).into_iter().find(|p| p.display == "Neo V8").unwrap();
        assert!((v8.plat.unwrap() - (95.0 * 0.10 + 2.0 * 0.40)).abs() < 0.01, "{:?}", v8.plat);
    }

    #[test]
    fn a_relic_with_a_valuable_rare_is_saved_for_a_squad() {
        let picks = World::new().neo(Goal::Platinum, Squad::Random);
        assert!(picks.iter().find(|p| p.display == "Neo V8").unwrap().save_for_squad());
        assert!(!picks[0].save_for_squad());
        assert!(World::new().neo(Goal::Platinum, Squad::RadiantShare).iter().all(|p| !p.save_for_squad()));
    }

    #[test]
    fn a_radiant_copy_is_saved_when_its_rare_is_needed_but_an_intact_one_is_not() {
        let mut world = World::new();
        world.own("Neo R1", Refinement::Radiant, 2);
        let picks = world.neo(Goal::Mastery, Squad::Random);
        let saved = |r| picks.iter().find(|p| p.display == "Neo R1" && p.refinement == r).unwrap().save_for_squad();
        assert!(saved(Refinement::Radiant));
        assert!(!saved(Refinement::Intact));
        assert_eq!(picks[0].refinement, Refinement::Intact);
    }

    #[test]
    fn a_share_uses_radiant_copies_or_says_to_refine_one() {
        let mut world = World::new();
        world.own("Neo R1", Refinement::Radiant, 2);
        let picks = world.neo(Goal::Mastery, Squad::RadiantShare);
        let find = |code: &str| picks.iter().find(|p| p.display == code).unwrap();
        assert_eq!((find("Neo R1").count, find("Neo R1").refine_first), (Some(2), false));
        assert_eq!((find("Neo K2").count, find("Neo K2").refine_first), (Some(3), true));
        assert!(picks.iter().all(|p| p.refinement == Refinement::Radiant));
    }

    #[test]
    fn a_pinned_prime_decides_only_with_a_fair_chance() {
        let mut world = World::new();
        world.pinned.insert("Nekros Prime".into());

        let alone = world.neo(Goal::Mastery, Squad::Random);
        assert_eq!((alone[0].display.as_str(), alone[0].for_pinned), ("Neo R1", false));

        let share = world.neo(Goal::Mastery, Squad::RadiantShare);
        assert_eq!((share[0].display.as_str(), share[0].for_pinned), ("Neo K2", true));
    }

    #[test]
    fn the_last_copies_of_a_relic_with_a_needed_rare_are_saved_for_a_squad() {
        for (copies, saved) in [(1, true), (COPIES_FOR_SQUAD, true), (COPIES_FOR_SQUAD + 1, false)] {
            let mut world = World::new();
            world.owned = OwnedRelics::default();
            world.own("Neo R1", Refinement::Intact, copies);
            assert_eq!(world.neo(Goal::Mastery, Squad::Random)[0].save_for_squad(), saved, "{copies} copies");
        }
    }

    #[test]
    fn of_similar_chances_the_relic_with_more_copies_comes_first() {
        let mut world = World::new();
        world.index = RelicIndex::new(vec![
            relic("Neo A1", [FILLER, FILLER, FILLER, "Rhino Prime Neuroptics Blueprint", FILLER, "Nova Prime Systems Blueprint"]),
            relic("Neo B2", [FILLER, FILLER, FILLER, "Rhino Prime Neuroptics Blueprint", FILLER, FILLER]),
            relic("Neo C3", ["Rhino Prime Neuroptics Blueprint", FILLER, FILLER, FILLER, FILLER, FILLER]),
        ]);
        world.owned = OwnedRelics::default();
        for (code, copies) in [("Neo A1", 4), ("Neo B2", 9), ("Neo C3", 1)] {
            world.own(code, Refinement::Intact, copies);
        }
        let picks = world.neo(Goal::Mastery, Squad::Random);
        let order: Vec<&str> = picks.iter().map(|p| p.display.as_str()).collect();
        assert_eq!(order, ["Neo C3", "Neo B2", "Neo A1"], "25%, then 11% with nine copies, then 13% with four");
    }

    #[test]
    fn a_part_already_owned_is_not_needed() {
        let mut world = World::new();
        let mut parts = OwnedPrimeParts::default();
        let neuroptics = PrimePart { prime: "Rhino Prime".into(), part: "Neuroptics".into() };
        crate::owned_parts::apply_count(&mut parts, &neuroptics, 1, Source::MemScan);
        world.parts = OwnedParts::new(parts, true);
        let picks = world.neo(Goal::Mastery, Squad::Random);
        let r1 = picks.iter().find(|p| p.display == "Neo R1").unwrap();
        assert_eq!(r1.needed, [PrimePart { prime: "Nova Prime".into(), part: "Systems".into() }]);
    }

    #[test]
    fn unknown_mastery_makes_nothing_needed() {
        let mut world = World::new();
        world.mastery = MasterySet::unknown("no account id");
        let picks = world.neo(Goal::Mastery, Squad::Random);
        assert!(picks.iter().all(|p| p.needed.is_empty() && p.needed_chance == 0.0));
    }

    #[test]
    fn an_unknown_price_is_not_zero_and_ranks_last() {
        let mut world = World::new();
        world.prices.remove("Nekros Prime Systems Blueprint");
        let picks = world.neo(Goal::Platinum, Squad::RadiantShare);
        assert_eq!((picks.last().unwrap().display.as_str(), picks.last().unwrap().plat), ("Neo K2", None));

        world.prices.insert("Nekros Prime Systems Blueprint".into(), None);
        let picks = world.neo(Goal::Platinum, Squad::RadiantShare);
        assert!(picks.iter().all(|p| p.plat.is_some()));
    }

    #[test]
    fn a_relic_only_seen_is_listed_without_a_count() {
        let mut world = World::new();
        world.owned.clear();
        mark_seen(&mut world.owned, "Neo K2", Refinement::Flawless);
        let picks = world.neo(Goal::Mastery, Squad::Random);
        assert_eq!((picks.len(), picks[0].count), (1, None));
        assert!(near(picks[0].needed_chance, 0.06), "{}", picks[0].needed_chance);
    }
}

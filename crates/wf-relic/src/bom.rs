//! What every unmastered Prime still needs, whatever relics the player owns.
//! Unlike [`crate::mastery_plan`] (a fissure-farming planner for the relics
//! already in hand), this goes through every part [`PartQuantities`] knows.

use crate::mastery::MasterySet;
use crate::part_quantities::PartQuantities;
use crate::prime_part::PrimePart;
use crate::relics::{all_relic_sources, RelicIndex};

/// A Prime Part the player doesn't have enough of for a build, or that was
/// never scanned.
#[derive(Debug, Clone)]
pub struct BomGap {
    pub part: PrimePart,
    /// How many a full build needs.
    pub build_quantity: u32,
    /// How many the player already owns; `None` when never scanned (unknown,
    /// not zero; see [`crate::OwnedParts::count`]).
    pub owned: Option<u32>,
    /// Every relic that can drop it, owned or not.
    pub relics: Vec<String>,
}

/// One unmastered Prime's parts, split into those still missing and the rest.
#[derive(Debug, Clone)]
pub struct BomPlan {
    /// Built prime name, e.g. "Ember Prime".
    pub prime: String,
    /// The missing parts, by name.
    pub gaps: Vec<BomGap>,
    /// How many of its parts aren't in `gaps`.
    pub covered: usize,
}

/// The plan of every unmastered Prime, by name.
///
/// A part is covered only when the player is known to own as many as a build
/// needs. Having a relic that can drop it isn't enough.
pub fn bom_plans(
    index: &RelicIndex,
    mastery: &MasterySet,
    quantities: &PartQuantities,
    owned_parts: &crate::OwnedParts,
) -> Vec<BomPlan> {
    let sources = all_relic_sources(index, mastery);
    quantities
        .primes()
        .into_iter()
        .filter(|prime| !mastery.is_mastered(prime))
        .map(|prime| {
            let mut gaps = Vec::new();
            let mut covered = 0;
            for (part, build_quantity) in quantities.parts_for(prime) {
                let part = PrimePart { prime: prime.to_string(), part };
                let owned = owned_parts.count(&part);
                if owned.is_some_and(|owned| owned >= build_quantity) {
                    covered += 1;
                } else {
                    let relics = sources.get(&part).cloned().unwrap_or_default();
                    gaps.push(BomGap { part, build_quantity, owned, relics });
                }
            }
            gaps.sort_by(|a, b| a.part.part.cmp(&b.part.part));
            BomPlan { prime: prime.to_string(), gaps, covered }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relics::{RelicIndex, RelicInfo, RelicReward};

    fn relic(display: &str, rewards: &[&str]) -> RelicInfo {
        let (tier, code) = display.split_once(' ').unwrap();
        RelicInfo {
            tier: tier.to_string(),
            code: code.to_string(),
            display: display.to_string(),
            rewards: rewards
                .iter()
                .map(|name| RelicReward {
                    item_name: name.to_string(),
                    rarity: "Uncommon".to_string(),
                    intact_chance: 0.0,
                    radiant_chance: 0.0,
                })
                .collect(),
        }
    }

    #[test]
    fn unmastered_primes_excludes_mastered_and_sorts_alphabetically() {
        let quantities = PartQuantities::from_entries_for_test(vec![
            ("Volt Prime".to_string(), "Blueprint".to_string(), 1),
            ("Ember Prime".to_string(), "Blueprint".to_string(), 1),
        ]);
        let mastery =
            MasterySet::of_primes_for_test(&["Ember Prime"]);
        let plans = bom_plans(&RelicIndex::new(Vec::new()), &mastery, &quantities, &crate::OwnedParts::default());
        assert_eq!(plans.iter().map(|p| p.prime.as_str()).collect::<Vec<_>>(), ["Volt Prime"]);
    }

    #[test]
    fn a_seen_relic_that_drops_a_part_doesnt_cover_it() {
        // Seeing a relic that can drop this part (never owning or building
        // it) is a known farming path, not possession — it must still show
        // up as a gap rather than being marked covered (this was the Afuris
        // Prime bug: the tab claimed "all parts covered" while the in-game
        // Foundry screen still showed missing Barrel/Receiver copies).
        let quantities = PartQuantities::from_entries_for_test(vec![(
            "Afentis Prime".to_string(),
            "Blueprint".to_string(),
            1,
        )]);
        let idx = RelicIndex::new(vec![relic("Axi A22", &["Afentis Prime Blueprint"])]);

        let plans = bom_plans(
            &idx,
            &MasterySet::of_primes_for_test(&[]),
            &quantities,
            &crate::OwnedParts::default(),
        );

        let afentis = plans.iter().find(|p| p.prime == "Afentis Prime").unwrap();
        assert_eq!(afentis.covered, 0);
        assert_eq!(afentis.gaps.len(), 1);
    }

    #[test]
    fn bom_plans_treats_unscanned_owned_as_a_gap() {
        let quantities = PartQuantities::from_entries_for_test(vec![(
            "Kompressa Prime".to_string(),
            "Barrel".to_string(),
            1,
        )]);
        let idx = RelicIndex::new(Vec::new()); // no relic evidence at all

        let plans = bom_plans(
            &idx,
            &MasterySet::of_primes_for_test(&[]),
            &quantities,
            &crate::OwnedParts::default(),
        );

        let kompressa = plans.iter().find(|p| p.prime == "Kompressa Prime").unwrap();
        assert_eq!(kompressa.gaps.len(), 1);
        assert_eq!(kompressa.gaps[0].owned, None);
    }

    #[test]
    fn bom_plans_shows_confirmed_zero_for_an_unscanned_gap_once_mem_scanned() {
        // Same fixture as the test above, but a mem-scanned `OwnedParts` — the
        // gap is still a gap (0 never meets a build quantity), but its
        // `owned` field should read `Some(0)`, not `None`.
        let quantities = PartQuantities::from_entries_for_test(vec![(
            "Kompressa Prime".to_string(),
            "Barrel".to_string(),
            1,
        )]);
        let idx = RelicIndex::new(Vec::new());

        let plans = bom_plans(
            &idx,
            &MasterySet::of_primes_for_test(&[]),
            &quantities,
            &crate::OwnedParts::new(Default::default(), true),
        );

        let kompressa = plans.iter().find(|p| p.prime == "Kompressa Prime").unwrap();
        assert_eq!(kompressa.gaps.len(), 1);
        assert_eq!(kompressa.gaps[0].owned, Some(0));
    }

    #[test]
    fn bom_plans_marks_a_part_covered_when_owned_meets_build_quantity() {
        // The Inventory/Sell scan shows enough already built — not a gap.
        let quantities = PartQuantities::from_entries_for_test(vec![(
            "Afuris Prime".to_string(),
            "Barrel".to_string(),
            1,
        )]);
        let idx = RelicIndex::new(Vec::new());
        let mut owned_parts = crate::OwnedPrimeParts::new();
        crate::owned_parts::apply_count(
            &mut owned_parts,
            &PrimePart { prime: "Afuris Prime".to_string(), part: "Barrel".to_string() },
            1,
            crate::owned::Source::Ocr,
        );

        let plans = bom_plans(
            &idx,
            &MasterySet::of_primes_for_test(&[]),
            &quantities,
            &crate::OwnedParts::new(owned_parts, false),
        );

        let afuris = plans.iter().find(|p| p.prime == "Afuris Prime").unwrap();
        assert_eq!(afuris.covered, 1);
        assert!(afuris.gaps.is_empty());
    }

    #[test]
    fn bom_plans_marks_a_part_a_gap_when_owned_is_below_build_quantity() {
        // Afuris Prime needs 2 Barrel; owning only 1 must still be a gap —
        // this is the reported bug: partial ownership was wrongly counted as
        // covered.
        let quantities = PartQuantities::from_entries_for_test(vec![(
            "Afuris Prime".to_string(),
            "Barrel".to_string(),
            2,
        )]);
        let idx = RelicIndex::new(Vec::new());
        let mut owned_parts = crate::OwnedPrimeParts::new();
        crate::owned_parts::apply_count(
            &mut owned_parts,
            &PrimePart { prime: "Afuris Prime".to_string(), part: "Barrel".to_string() },
            1,
            crate::owned::Source::Ocr,
        );

        let plans = bom_plans(
            &idx,
            &MasterySet::of_primes_for_test(&[]),
            &quantities,
            &crate::OwnedParts::new(owned_parts, false),
        );

        let afuris = plans.iter().find(|p| p.prime == "Afuris Prime").unwrap();
        assert_eq!(afuris.covered, 0);
        assert_eq!(afuris.gaps.len(), 1);
        assert_eq!(afuris.gaps[0].owned, Some(1));
    }

    #[test]
    fn a_gap_names_every_relic_that_drops_it() {
        let quantities =
            PartQuantities::from_entries_for_test(vec![("Rubico Prime".to_string(), "Barrel".to_string(), 1)]);
        let idx = RelicIndex::new(vec![
            relic("Lith V1", &["Rubico Prime Barrel", "Rubico Prime Barrel"]),
            relic("Axi H3", &["Rubico Prime Barrel"]),
            relic("Neo N1", &["Rubico Prime Stock"]),
        ]);
        let plans =
            bom_plans(&idx, &MasterySet::of_primes_for_test(&[]), &quantities, &crate::OwnedParts::default());
        assert_eq!(plans[0].gaps[0].relics, ["Axi H3", "Lith V1"]);
    }
}

//! Which Prime Part a name means — the one place the app splits a display name
//! into the Built prime and the part of it.
//!
//! Every Prime's name ends in the word "Prime" and nothing else in it is that
//! word (checked against all 177 Primes in WFCD), so the split is purely
//! positional: `"Paris Prime Lower Limb"` is part `"Lower Limb"` of `"Paris
//! Prime"`. That makes labels from relic drop tables, warframe.market and the
//! Inventory screen compare equal to [`PartQuantities`]' keys without a list of
//! part words to keep up to date.

use std::fmt;

use crate::part_quantities::PartQuantities;

/// One craftable component of a Built prime (CONTEXT.md's "Prime Part"): its
/// own Blueprint, or a piece like Chassis/Systems/Neuroptics (or a weapon's
/// equivalent).
///
/// Displays as `"Ember Prime Systems"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrimePart {
    /// Built prime display name, e.g. "Ember Prime".
    pub prime: String,
    /// Component label, e.g. "Systems", "Lower Limb", "Blueprint".
    pub part: String,
}

impl fmt::Display for PrimePart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.prime, self.part)
    }
}

/// The [`PrimePart`] a reward or market item name refers to. A component's
/// trailing "Blueprint" is dropped (`"Ember Prime Systems Blueprint"` is
/// Systems); a name with no component is the Prime's own Blueprint, whether or
/// not it says so (`"Cobra & Crane Prime"`).
///
/// A name that isn't a Prime's (`"Forma Blueprint"`) gets itself as `prime`,
/// which matches no Prime in any catalogue.
pub fn prime_part(name: &str) -> PrimePart {
    let words: Vec<&str> = name.split_whitespace().collect();
    let split = words.iter().position(|w| *w == "Prime").map_or_else(
        || words.len() - usize::from(words.last() == Some(&"Blueprint")),
        |i| i + 1,
    );
    let (prime, part) = words.split_at(split);
    let part = match part {
        [] | ["Blueprint"] => "Blueprint".to_string(),
        [component @ .., "Blueprint"] => component.join(" "),
        component => component.join(" "),
    };
    PrimePart { prime: prime.join(" "), part }
}

/// The Built prime a reward belongs to, e.g. `"Ember Prime Systems Blueprint"`
/// → `"Ember Prime"`.
pub fn built_name(reward: &str) -> String {
    prime_part(reward).prime
}

/// Resolve an Inventory/Sell screen card's OCR'd label. Unlike a name from a
/// catalogue, a scanned label may be misread, so it only counts if
/// `quantities` knows exactly that part of that Prime — otherwise `None`,
/// never a guess (ADR-0011).
pub fn inventory_prime_part(label: &str, quantities: &PartQuantities) -> Option<PrimePart> {
    let part = prime_part(label);
    quantities.get(&part).is_some().then_some(part)
}

/// The catalogue label for a part, e.g. `"Ember Prime Systems Blueprint"` —
/// the inverse of [`prime_part`].
pub fn reward_label(part: &PrimePart) -> String {
    if part.part == "Blueprint" {
        part.to_string()
    } else {
        format!("{part} Blueprint")
    }
}

/// Bow limbs were once saved as plain "Lower"/"Upper". The current name of a
/// part that may come from an older file.
pub(crate) fn current_part_name(saved: &str) -> &str {
    match saved {
        "Lower" => "Lower Limb",
        "Upper" => "Upper Limb",
        current => current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pp(prime: &str, part: &str) -> PrimePart {
        PrimePart { prime: prime.to_string(), part: part.to_string() }
    }

    #[test]
    fn splits_a_name_after_the_word_prime() {
        for (name, prime, part) in [
            ("Ember Prime Systems Blueprint", "Ember Prime", "Systems"),
            ("Akstiletto Prime Barrel", "Akstiletto Prime", "Barrel"),
            ("Ember Prime Blueprint", "Ember Prime", "Blueprint"),
            // WFCD omits "Blueprint" from some weapons' own blueprint.
            ("Cobra & Crane Prime", "Cobra & Crane Prime", "Blueprint"),
            // Two-word parts stay whole, and distinct.
            ("Paris Prime Lower Limb", "Paris Prime", "Lower Limb"),
            ("Paris Prime Upper Limb", "Paris Prime", "Upper Limb"),
            ("Kavasa Prime Kubrow Collar Blueprint", "Kavasa Prime", "Kubrow Collar"),
        ] {
            assert_eq!(prime_part(name), pp(prime, part), "{name}");
        }
    }

    #[test]
    fn a_non_prime_name_is_its_own_group() {
        assert_eq!(prime_part("Forma Blueprint"), pp("Forma", "Blueprint"));
        assert_eq!(prime_part("Riven Sliver"), pp("Riven Sliver", "Blueprint"));
        assert_eq!(prime_part(""), pp("", "Blueprint"));
    }

    #[test]
    fn reward_label_is_undone_by_prime_part() {
        for part in [pp("Ember Prime", "Systems"), pp("Ember Prime", "Blueprint"), pp("Paris Prime", "Lower Limb")] {
            assert_eq!(prime_part(&reward_label(&part)), part);
        }
        assert_eq!(reward_label(&pp("Ember Prime", "Systems")), "Ember Prime Systems Blueprint");
        assert_eq!(reward_label(&pp("Ember Prime", "Blueprint")), "Ember Prime Blueprint");
    }

    #[test]
    fn a_scanned_label_must_name_a_known_part_exactly() {
        let quantities = PartQuantities::from_entries_for_test(vec![
            ("Paris Prime".to_string(), "Lower Limb".to_string(), 1),
        ]);
        let resolve = |label| inventory_prime_part(label, &quantities);
        assert_eq!(resolve("Paris Prime Lower Limb"), Some(pp("Paris Prime", "Lower Limb")));
        assert_eq!(resolve("Paris Prime Lower"), None); // cut off
        assert_eq!(resolve("Paris Prime Lowcr Limb"), None); // misread
        assert_eq!(resolve("Volnus Prime Lower Limb"), None);
    }
}

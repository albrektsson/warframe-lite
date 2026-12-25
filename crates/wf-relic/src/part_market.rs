//! Per-Prime-Part market info (vaulted status + ducat value) for the
//! Equipment category-tree view.
//!
//! Both facts live on the warframe.market item catalogue
//! ([`wf_data::items::Item`]); [`resolve`] joins them to the parts
//! [`PartQuantities`] knows.

use std::collections::HashMap;

use crate::index::ItemIndex;
use crate::prime_part::{prime_part, PrimePart};
use crate::part_quantities::PartQuantities;

/// A part's resolved market facts — both already fetched via the item
/// catalogue but never surfaced in `wf-browse` before the Equipment
/// category-tree view.
#[derive(Debug, Clone, Copy, Default)]
pub struct PartMarketInfo {
    pub vaulted: bool,
    pub ducats: Option<u32>,
}

/// Every known part's market facts, joined on part identity: a catalogue item
/// counts only if its name is exactly that part's. A part warframe.market
/// doesn't list is absent (no vaulted badge/ducat value shown), not guessed.
pub fn resolve(quantities: &PartQuantities, items: &ItemIndex) -> HashMap<PrimePart, PartMarketInfo> {
    items
        .all()
        .iter()
        .map(|item| (prime_part(&item.name), item))
        .filter(|(part, _)| quantities.get(part).is_some())
        .map(|(part, item)| (part, PartMarketInfo { vaulted: item.vaulted, ducats: item.ducats }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::normalize;
    use wf_data::items::Item;

    fn item(name: &str, ducats: Option<u32>, vaulted: bool) -> Item {
        Item { slug: normalize(name), name: name.to_string(), ducats, tags: vec![], vaulted }
    }

    #[test]
    fn resolve_finds_matches_and_skips_unmatched_parts() {
        let quantities = PartQuantities::from_entries_for_test(vec![
            ("Ember Prime".to_string(), "Systems".to_string(), 1),
            ("Ember Prime".to_string(), "Nonexistent".to_string(), 1),
        ]);
        let items = ItemIndex::new(vec![item("Ember Prime Systems Blueprint", Some(45), true)]);
        let info = resolve(&quantities, &items);

        let systems = PrimePart { prime: "Ember Prime".to_string(), part: "Systems".to_string() };
        let resolved = info.get(&systems).expect("Systems should have resolved");
        assert_eq!(resolved.ducats, Some(45));
        assert!(resolved.vaulted);

        let nonexistent = PrimePart { prime: "Ember Prime".to_string(), part: "Nonexistent".to_string() };
        assert!(!info.contains_key(&nonexistent));
    }
}

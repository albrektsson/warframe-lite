//! The owned-riven set: what `wf-mem`'s mem-scan persists to `rivens.json`
//! and `wf-browse`'s Rivens tab reads.
//!
//! Unlike [`crate::OwnedPrimeParts`]/[`crate::OwnedRelics`], there is no
//! OCR-scanner writer to reconcile against and no Seen/Confirmed trust
//! tiers to track (ADR-0009's concern doesn't apply — see
//! `crates/wf-mem/src/riven.rs`'s module doc and
//! `docs/specs/riven-browse-tab.md` §6: rivens are read-only, mem-scan is
//! the only source). `parse_rivens` already returns every real riven
//! currently in `Upgrades[]` in one pass, so there's nothing to merge —
//! each mem-scan's decoded result *is* the new ground truth, wholesale.

use crate::riven_decode::DecodedRiven;

/// The persisted owned-riven set: every decoded Unveiled riven from the most
/// recent mem-scan. No stable per-riven id exists in the raw mobile
/// inventory payload (`crates/wf-mem/src/riven.rs::Riven` doesn't carry
/// one), so entries aren't keyed — a full list, replaced wholesale on every
/// scan (see [`crate::OwnedInventory::replace_rivens`]).
pub type OwnedRivens = Vec<DecodedRiven>;

/// A minimal riven for `weapon_name`, for tests across this crate.
#[cfg(test)]
pub(crate) fn riven_for_test(weapon_name: &str) -> DecodedRiven {
    DecodedRiven {
        weapon_name: weapon_name.to_string(),
        weapon_unique_name: format!("/Lotus/Weapons/{weapon_name}"),
        mod_category: crate::riven_catalogue::RivenModCategory::Rifle,
        polarity: None,
        mastery_req: None,
        rank: 8,
        rerolls: 0,
        stats: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_rivens_roundtrips_through_json() {
        let owned: OwnedRivens = vec![riven_for_test("Soma Prime")];
        let json = serde_json::to_string(&owned).unwrap();
        let back: OwnedRivens = serde_json::from_str(&json).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].weapon_name, "Soma Prime");
    }
}

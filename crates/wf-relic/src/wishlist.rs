//! The hand-curated equipment wishlist: Prime Parts the player has flagged as
//! wanted, independent of mastery status. Unlike every other persisted set in
//! this crate, there's no scan or API source behind it — the player's stated
//! intent *is* the data (see ADR-0004, CONTEXT.md's "Wishlisted part").

use std::collections::HashSet;

use crate::prime_part::{current_part_name, prime_part, PrimePart};

/// The persisted wishlist: a flat set of Prime Part display names (see
/// [`key`]), serialised to `wishlist.json`.
pub type Wishlist = HashSet<String>;

const WISHLIST_FILE: &str = "wishlist.json";

/// The saved wishlist, empty if there is none yet.
pub fn load() -> Wishlist {
    let saved: Wishlist = wf_data::cache::load_blob(WISHLIST_FILE).map(|s| s.value).unwrap_or_default();
    saved.iter().map(|k| current_key(k)).collect()
}

/// A saved key under its part's current name (see [`current_part_name`]).
fn current_key(saved: &str) -> String {
    let part = prime_part(saved);
    key(&PrimePart { part: current_part_name(&part.part).to_string(), ..part })
}

/// Persist the wishlist. Unlike the scan-derived [`crate::OwnedInventory`],
/// `wf-browse` may write this directly (ADR-0004): a hand-curated list has no
/// scanned ground truth to diverge from.
pub fn save(wishlist: &Wishlist) -> anyhow::Result<()> {
    wf_data::cache::save_blob(WISHLIST_FILE, wishlist)
}

/// A Prime Part's wishlist key, e.g. `PrimePart { prime: "Ember Prime",
/// part: "Systems" }` → `"Ember Prime Systems"`. The same key is used both to
/// mark/unmark a part on `wf-browse`'s Mastery tab and to test membership
/// against a reward row's matched name (via [`crate::prime_part::prime_part`]).
pub fn key(part: &PrimePart) -> String {
    part.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_combines_prime_and_part() {
        let part = PrimePart { prime: "Ember Prime".to_string(), part: "Systems".to_string() };
        assert_eq!(key(&part), "Ember Prime Systems");
    }

    #[test]
    fn a_limb_wishlisted_under_its_old_name_is_kept() {
        assert_eq!(current_key("Paris Prime Lower"), "Paris Prime Lower Limb");
        assert_eq!(current_key("Paris Prime Lower Limb"), "Paris Prime Lower Limb");
        assert_eq!(current_key("Ember Prime Blueprint"), "Ember Prime Blueprint");
    }

    #[test]
    fn wishlist_roundtrips_through_json() {
        let mut wishlist = Wishlist::new();
        wishlist.insert("Ember Prime Systems".to_string());
        let json = serde_json::to_string(&wishlist).unwrap();
        let back: Wishlist = serde_json::from_str(&json).unwrap();
        assert!(back.contains("Ember Prime Systems"));
        assert!(!back.contains("Ember Prime Chassis"));
    }
}

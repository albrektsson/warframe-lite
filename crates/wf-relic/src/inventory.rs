//! The player's owned inventory: the one place that knows which files hold
//! it, who may change what, and what a missing entry means.
//!
//! Three writers feed it, each through its own method: the overlay's OCR
//! scanners ([`OwnedInventory::update_relics`]/[`OwnedInventory::update_parts`],
//! merging one confirmed reading at a time), `wf-mem`'s mem-scan (the
//! `replace_*` methods, an exact snapshot), and the player clearing entries in
//! `wf-browse` ([`OwnedInventory::clear_relic`]/[`OwnedInventory::reset_relics`],
//! delete-only per ADR-0010). Every write is atomic and serialized across
//! processes by [`wf_data::cache::Store`].
//!
//! **Absence only proves zero for what the catalogue can name.** A mem-scan
//! lists everything the player owns, so an entry missing from it is a
//! confirmed zero (ADR-0009) — but only if the catalogue used to decode the
//! scan could have produced that entry at all. An entry the catalogue has no
//! name for might be exactly the one that failed to decode, so it is kept.
//! With no catalogue at all (offline, nothing cached) a mem-scan therefore
//! changes nothing instead of erasing everything.

use anyhow::Result;
use wf_data::cache::{Stamped, Store};

use crate::prime_part::PrimePart;
use crate::owned::{self, OwnedRelics, Refinement};
use crate::owned_parts::{self, OwnedParts, OwnedPrimeParts};
use crate::owned_rivens::OwnedRivens;
use crate::part_quantities::PartQuantities;
use crate::relic_names::RelicNameIndex;
use crate::riven_catalogue::RivenCatalogue;
use crate::riven_decode::DecodedRiven;

const RELICS_FILE: &str = "owned-relics.json";
const PARTS_FILE: &str = "owned-prime-parts.json";
const WEAPONS_FILE: &str = "riven-weapons-v1.json";
const RIVENS_FILE: &str = "rivens.json";

/// Records that a mem-scan of Prime Parts has completed at least once — kept
/// apart from [`PARTS_FILE`] because an all-zero inventory is exactly the case
/// that must be told apart from "never scanned" (see [`OwnedParts::count`]).
const PARTS_MEM_SCANNED_FILE: &str = "owned-prime-parts-mem-scanned.json";

/// Identity of the files behind an inventory snapshot.
#[derive(Debug, PartialEq, Eq)]
pub struct InventoryRevision {
    relics: Option<(std::time::SystemTime, u64)>,
    parts_and_rivens: [Option<(std::time::SystemTime, u64)>; 4],
}

impl InventoryRevision {
    pub fn same_parts_and_rivens(&self, other: &Self) -> bool {
        self.parts_and_rivens == other.parts_and_rivens
    }
}

/// Handle onto the persisted owned inventory (see the module doc).
#[derive(Debug, Clone)]
pub struct OwnedInventory {
    store: Store,
}

impl OwnedInventory {
    /// The player's real inventory, in the app's cache directory. If there is
    /// no such directory, it reads as never scanned and every write fails.
    pub fn open() -> Self {
        let store = Store::open().unwrap_or_else(|e| {
            tracing::warn!("owned inventory unavailable: {e:#}");
            Store::at("/dev/null/warframe-lite")
        });
        Self { store }
    }

    /// An inventory in a store of the caller's choosing — for tests.
    pub fn at(store: Store) -> Self {
        Self { store }
    }

    /// Compare inventory files without parsing their contents on every tick.
    pub fn revision(&self) -> InventoryRevision {
        let files = [PARTS_FILE, PARTS_MEM_SCANNED_FILE, RIVENS_FILE, WEAPONS_FILE];
        InventoryRevision {
            relics: self.store.revision(RELICS_FILE),
            parts_and_rivens: files.map(|name| self.store.revision(name)),
        }
    }

    /// Owned relics, or `None` if none have ever been scanned.
    pub fn relics(&self) -> Option<Stamped<OwnedRelics>> {
        self.store.load(RELICS_FILE)
    }

    /// Owned Prime Parts — empty, with every count unknown, if never scanned.
    pub fn parts(&self) -> OwnedParts {
        let mut counts: OwnedPrimeParts =
            self.store.load(PARTS_FILE).map(|s| s.value).unwrap_or_default();
        owned_parts::rename_old_parts(&mut counts);
        let mem_scanned = self.store.load::<bool>(PARTS_MEM_SCANNED_FILE).is_some();
        OwnedParts::new(counts, mem_scanned)
    }

    pub fn known_weapons(&self) -> std::collections::BTreeSet<String> {
        self.store.load(WEAPONS_FILE).map(|s| s.value).unwrap_or_default()
    }

    pub fn replace_known_weapons(&self, names: &std::collections::BTreeSet<String>) -> Result<()> {
        self.store.save(WEAPONS_FILE, names)
    }

    /// Every Unveiled riven from the last mem-scan.
    pub fn rivens(&self) -> OwnedRivens {
        self.store.load(RIVENS_FILE).map(|s| s.value).unwrap_or_default()
    }

    /// Fold OCR readings into the relics on disk now; saved if `f` returns
    /// `true`. Returns whether a save happened.
    pub fn update_relics(&self, f: impl FnOnce(&mut OwnedRelics) -> bool) -> Result<bool> {
        self.store.update(RELICS_FILE, f)
    }

    /// [`Self::update_relics`], for Prime Parts.
    pub fn update_parts(&self, f: impl FnOnce(&mut OwnedPrimeParts) -> bool) -> Result<bool> {
        self.store.update(PARTS_FILE, |owned| {
            owned_parts::rename_old_parts(owned);
            f(owned)
        })
    }

    /// Forget one relic entry at the player's request (ADR-0010).
    pub fn clear_relic(&self, code: &str, refinement: Refinement) -> Result<()> {
        self.store
            .update(RELICS_FILE, |owned: &mut OwnedRelics| {
                let known = owned.get(code).is_some_and(|by_ref| by_ref.contains_key(&refinement));
                owned::clear_entry(owned, code, refinement);
                known
            })
            .map(|_| ())
    }

    /// Back up and forget every relic entry at the player's request (ADR-0010).
    pub fn reset_relics(&self) -> Result<()> {
        self.store.reset(RELICS_FILE)
    }

    /// Make `snapshot` — a mem-scan decoded with `names` — the owned relics.
    /// Returns how many existing entries were kept because `names` can't vouch
    /// for their absence (see the module doc).
    pub fn replace_relics(
        &self,
        snapshot: &[(String, Refinement, u32)],
        names: &RelicNameIndex,
    ) -> Result<usize> {
        let mut kept = 0;
        self.store.update(RELICS_FILE, |owned: &mut OwnedRelics| {
            kept = owned::apply_exact_snapshot(owned, snapshot, |code, r| names.can_name(code, r));
            !names.is_empty()
        })?;
        Ok(kept)
    }

    /// [`Self::replace_relics`], for Prime Parts decoded with `quantities`.
    pub fn replace_parts(&self, snapshot: &[(PrimePart, u32)], quantities: &PartQuantities) -> Result<usize> {
        let mut kept = 0;
        let saved = self.store.update(PARTS_FILE, |owned: &mut OwnedPrimeParts| {
            owned_parts::rename_old_parts(owned);
            kept = owned_parts::apply_exact_snapshot(owned, snapshot, |prime| quantities.has_prime(prime));
            !quantities.is_empty()
        })?;
        if saved {
            self.store.save(PARTS_MEM_SCANNED_FILE, &true)?;
        }
        Ok(kept)
    }

    /// [`Self::replace_relics`], for Unveiled rivens decoded with `catalogue`.
    /// OCR never sees rivens, so there is nothing to merge with beyond keeping
    /// what the catalogue can't name.
    pub fn replace_rivens(&self, snapshot: Vec<DecodedRiven>, catalogue: &RivenCatalogue) -> Result<usize> {
        let mut kept = 0;
        self.store.update(RIVENS_FILE, |owned: &mut OwnedRivens| {
            owned.retain(|r| catalogue.weapon(&r.weapon_unique_name).is_none());
            kept = owned.len();
            owned.extend(snapshot);
            !catalogue.is_empty()
        })?;
        Ok(kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limb_counts_saved_under_their_old_names_are_still_found() {
        let dir = std::env::temp_dir().join(format!("wf-relic-limbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::at(&dir);
        let part = |part: &str| PrimePart { prime: "Paris Prime".to_string(), part: part.to_string() };
        let mut old = OwnedPrimeParts::new();
        owned_parts::apply_count(&mut old, &part("Lower"), 2, crate::Source::Ocr);
        store.save(PARTS_FILE, &old).unwrap();

        let parts = OwnedInventory::at(store).parts();
        assert_eq!(parts.count(&part("Lower Limb")), Some(2));
        assert_eq!(parts.count(&part("Lower")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use crate::owned::Source;
    use crate::relic_names::RelicIdentity;

    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(tag: &str) -> (Self, OwnedInventory) {
            let dir = std::env::temp_dir().join(format!("wf-inventory-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let inventory = OwnedInventory::at(Store::at(&dir));
            (Self(dir), inventory)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(codes: &[&str]) -> RelicNameIndex {
        RelicNameIndex::from_entries_for_test(
            codes
                .iter()
                .map(|c| {
                    let (tier, code) = c.split_once(' ').unwrap();
                    let identity = RelicIdentity {
                        tier: tier.into(),
                        code: code.into(),
                        refinement: "Intact".into(),
                    };
                    (format!("/{c}"), identity)
                })
                .collect(),
        )
    }

    fn seed_relics(inv: &OwnedInventory, codes: &[&str]) {
        inv.update_relics(|owned| {
            for c in codes {
                owned::apply_confirmed_count(owned, c, Refinement::Intact, 4, Source::Ocr);
            }
            true
        })
        .unwrap();
    }

    fn relic_codes(inv: &OwnedInventory) -> Vec<String> {
        let mut codes: Vec<String> = inv.relics().map(|s| s.value.into_keys().collect()).unwrap_or_default();
        codes.sort();
        codes
    }

    fn pp(prime: &str, part: &str) -> PrimePart {
        PrimePart { prime: prime.into(), part: part.into() }
    }

    fn quantities(primes: &[&str]) -> PartQuantities {
        PartQuantities::from_entries_for_test(
            primes.iter().map(|p| (p.to_string(), "Systems".to_string(), 1)).collect(),
        )
    }

    #[test]
    fn a_scan_with_no_name_catalogue_erases_nothing() {
        // Regression: an unavailable catalogue decoded nothing, and the empty
        // snapshot then wiped every owned relic as a "confirmed zero".
        let (_dir, inv) = Scratch::new("no-names");
        seed_relics(&inv, &["Axi A1", "Lith B2"]);
        assert_eq!(inv.replace_relics(&[], &RelicNameIndex::empty()).unwrap(), 2);
        assert_eq!(relic_codes(&inv), ["Axi A1", "Lith B2"]);
    }

    #[test]
    fn a_scan_clears_what_it_can_name_and_keeps_what_it_cannot() {
        let (_dir, inv) = Scratch::new("partial");
        seed_relics(&inv, &["Axi A1", "Lith B2", "Neo New9"]);
        let kept = inv
            .replace_relics(&[("Axi A1".into(), Refinement::Intact, 7)], &names(&["Axi A1", "Lith B2"]))
            .unwrap();
        assert_eq!(kept, 1);
        assert_eq!(relic_codes(&inv), ["Axi A1", "Neo New9"]);
    }

    #[test]
    fn a_scan_that_finds_nothing_with_a_working_catalogue_is_a_real_zero() {
        let (_dir, inv) = Scratch::new("zero");
        seed_relics(&inv, &["Axi A1"]);
        inv.replace_relics(&[], &names(&["Axi A1"])).unwrap();
        assert_eq!(relic_codes(&inv), Vec::<String>::new());
    }

    #[test]
    fn a_parts_scan_without_a_catalogue_proves_no_zeros() {
        let (_dir, inv) = Scratch::new("parts-none");
        let systems = pp("Ember Prime", "Systems");
        inv.update_parts(|o| { owned_parts::apply_count(o, &systems, 2, Source::Ocr); true }).unwrap();
        inv.replace_parts(&[], &PartQuantities::empty()).unwrap();
        assert_eq!(inv.parts().count(&systems), Some(2));
        assert_eq!(inv.parts().count(&pp("Rhino Prime", "Systems")), None);
    }

    #[test]
    fn a_parts_scan_turns_unknown_into_zero_even_when_it_finds_nothing() {
        let (_dir, inv) = Scratch::new("parts-zero");
        let ember = pp("Ember Prime", "Systems");
        assert_eq!(inv.parts().count(&ember), None);
        inv.replace_parts(&[], &quantities(&["Ember Prime"])).unwrap();
        assert_eq!(inv.parts().count(&ember), Some(0));
    }

    #[test]
    fn a_parts_scan_keeps_a_prime_missing_from_a_partial_catalogue() {
        let (_dir, inv) = Scratch::new("parts-partial");
        let (ember, gram) = (pp("Ember Prime", "Systems"), pp("Gram Prime", "Blade"));
        inv.update_parts(|o| {
            owned_parts::apply_count(o, &ember, 2, Source::Ocr);
            owned_parts::apply_count(o, &gram, 3, Source::Ocr);
            true
        })
        .unwrap();
        assert_eq!(inv.replace_parts(&[], &quantities(&["Ember Prime"])).unwrap(), 1);
        assert_eq!(inv.parts().count(&ember), Some(0));
        assert_eq!(inv.parts().count(&gram), Some(3));
    }

    #[test]
    fn rivens_survive_a_scan_without_a_catalogue() {
        let (_dir, inv) = Scratch::new("rivens");
        inv.store.save(RIVENS_FILE, &vec![crate::owned_rivens::riven_for_test("Soma")]).unwrap();
        assert_eq!(inv.replace_rivens(Vec::new(), &RivenCatalogue::empty()).unwrap(), 1);
        assert_eq!(inv.rivens().len(), 1);
    }

    #[test]
    fn clearing_forgets_one_entry_and_reset_forgets_all_with_a_backup() {
        let (dir, inv) = Scratch::new("clear");
        inv.clear_relic("Axi A1", Refinement::Intact).unwrap();
        assert!(inv.relics().is_none(), "clearing nothing must not create the file");
        seed_relics(&inv, &["Axi A1", "Lith B2"]);
        inv.clear_relic("Axi A1", Refinement::Intact).unwrap();
        assert_eq!(relic_codes(&inv), ["Lith B2"]);
        inv.reset_relics().unwrap();
        assert!(inv.relics().is_none());
        assert!(dir.0.join("owned-relics.json.bak").exists());
    }
}

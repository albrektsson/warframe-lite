//! The trust rules between "a frame seemed to say this" and "the player owns
//! this" (ADR-0005, ADR-0009), for both OCR grid scanners. A session lives as
//! long as one continuous scan of one screen: frames of observations go in,
//! changes to the owned set come out. Capture, OCR and saving are the
//! caller's; nothing here needs a screen.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use wf_ocr::gridscan::ObsKind;
use wf_relic::{owned_parts, OwnedPrimeParts, OwnedRelics, PrimePart, Refinement, Source};

/// How many frames must agree on a count before it is believed. Two is enough
/// to defeat a lone OCR outlier while still confirming within a single dwell
/// on the card; mode-voting lets the true value overtake a wrong pair as the
/// player keeps scrolling (see ADR-0005).
const AGREEMENT: u32 = 2;

/// The bar to overwrite a count last written by a mem-scan, which is exact
/// rather than a frame-agreement estimate (ADR-0009's revision): high enough
/// that a stray misread pair can't clear it, still reachable by dwelling on
/// the card. Once cleared, the entry's source flips to `Ocr` and the normal
/// bar applies from then on.
const AGREEMENT_OVER_MEMSCAN: u32 = AGREEMENT * 4;

/// How many frames must resolve the same relic identity before it's marked
/// Seen. `RelicIndex::best_match` still occasionally ties two real codes on a
/// garbled read, so one frame isn't enough (see ADR-0009).
const SEEN_AGREEMENT: u32 = 2;

/// Count votes, and which confirmed values were already applied, so a stable
/// count is written once per session rather than on every frame.
struct Votes<K: Eq + Hash> {
    tally: wf_ocr::Tally<K>,
    applied: HashMap<K, u32>,
}

impl<K: Eq + Hash + Clone> Votes<K> {
    fn new() -> Self {
        Self { tally: wf_ocr::Tally::new(), applied: HashMap::new() }
    }

    /// Record one frame's reading; returns the confirmed count when it's newly
    /// believable, given who wrote the count it would replace.
    fn cast(&mut self, key: &K, count: u32, current: Option<Source>) -> Option<u32> {
        self.tally.record(key.clone(), count);
        let bar = match current {
            Some(Source::MemScan) => AGREEMENT_OVER_MEMSCAN,
            _ => AGREEMENT,
        };
        let confirmed = self.tally.confirmed(key, bar)?;
        (self.applied.insert(key.clone(), confirmed) != Some(confirmed)).then_some(confirmed)
    }
}

type RelicKey = (String, Refinement);

/// One continuous scan of the Void Relics screen.
pub(crate) struct RelicSession {
    votes: Votes<RelicKey>,
    identity_reads: HashMap<RelicKey, u32>,
    newly_seen: HashSet<RelicKey>,
}

impl RelicSession {
    pub(crate) fn new() -> Self {
        Self { votes: Votes::new(), identity_reads: HashMap::new(), newly_seen: HashSet::new() }
    }

    /// Fold one frame into `owned`. Returns whether anything changed.
    ///
    /// Only a frame of a list that was `still` says anything: the blur of a
    /// moving one makes digits disappear, the same way in several frames (`x21`
    /// read as 2, `N13` as N3), so agreement doesn't catch it.
    pub(crate) fn observe(
        &mut self,
        owned: &mut OwnedRelics,
        frame: &[(RelicKey, ObsKind)],
        still: bool,
    ) -> bool {
        if !still {
            return false;
        }
        let mut changed = false;
        for (key, kind) in frame {
            let (code, refinement) = (&key.0, key.1);
            // Any cleanly-resolved identity counts toward Seen, whether or not
            // its count was readable (ADR-0009).
            if !matches!(kind, ObsKind::Unowned) {
                let reads = self.identity_reads.entry(key.clone()).or_insert(0);
                *reads += 1;
                if *reads >= SEEN_AGREEMENT && wf_relic::mark_seen(owned, code, refinement) {
                    self.newly_seen.insert(key.clone());
                    changed = true;
                }
            }
            let count = match kind {
                ObsKind::Count(n) => *n,
                ObsKind::Unowned => 0, // the eye icon: a confirmed zero
                ObsKind::Abstain => continue,
            };
            let current = wf_relic::count_source(owned, code, refinement);
            if let Some(confirmed) = self.votes.cast(key, count, current) {
                wf_relic::apply_confirmed_count(owned, code, refinement, confirmed, Source::Ocr);
                changed = true;
            }
        }
        changed
    }

    /// The last [`Self::observe`]'s changes never reached disk: let confirmed
    /// counts be applied again instead of treating them as already written.
    pub(crate) fn save_failed(&mut self) {
        self.votes.applied.clear();
    }

    /// Relics that became Seen this session.
    pub(crate) fn seen(&self) -> usize {
        self.newly_seen.len()
    }

    /// Relics whose count was confirmed this session.
    pub(crate) fn confirmed(&self) -> usize {
        self.votes.applied.len()
    }
}

/// One continuous scan of the Inventory/Sell screen's Prime Parts — no Seen
/// tier: name and badge are read together, so there's nothing for it to
/// distinguish.
pub(crate) struct PartSession {
    votes: Votes<PrimePart>,
}

impl PartSession {
    pub(crate) fn new() -> Self {
        Self { votes: Votes::new() }
    }

    /// Fold one frame into `owned`. Returns whether anything changed.
    pub(crate) fn observe(&mut self, owned: &mut OwnedPrimeParts, frame: &[(PrimePart, ObsKind)]) -> bool {
        let mut changed = false;
        for (part, kind) in frame {
            // This screen never lists an unowned card, so only counts matter.
            let ObsKind::Count(n) = kind else { continue };
            if let Some(confirmed) = self.votes.cast(part, *n, owned_parts::source(owned, part)) {
                owned_parts::apply_count(owned, part, confirmed, Source::Ocr);
                changed = true;
            }
        }
        changed
    }

    /// See [`RelicSession::save_failed`].
    pub(crate) fn save_failed(&mut self) {
        self.votes.applied.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> RelicKey {
        ("Axi B3".to_string(), Refinement::Intact)
    }

    fn count(owned: &OwnedRelics) -> Option<u32> {
        wf_relic::owned_counts(owned).get("Axi B3").copied()
    }

    #[test]
    fn one_frame_proves_nothing_and_two_confirm_seen_and_count() {
        let (mut s, mut owned) = (RelicSession::new(), OwnedRelics::new());
        assert!(!s.observe(&mut owned, &[(key(), ObsKind::Count(5))], true));
        assert!(owned.is_empty());
        assert!(s.observe(&mut owned, &[(key(), ObsKind::Count(5))], true));
        assert_eq!(count(&owned), Some(5));
        assert_eq!((s.seen(), s.confirmed()), (1, 1));
        // A stable count isn't rewritten every frame.
        assert!(!s.observe(&mut owned, &[(key(), ObsKind::Count(5))], true));
    }

    #[test]
    fn an_unreadable_badge_still_counts_toward_seen() {
        let (mut s, mut owned) = (RelicSession::new(), OwnedRelics::new());
        s.observe(&mut owned, &[(key(), ObsKind::Abstain)], true);
        assert!(s.observe(&mut owned, &[(key(), ObsKind::Abstain)], true));
        assert!(owned["Axi B3"][&Refinement::Intact].seen);
        assert_eq!(count(&owned), None);
    }

    #[test]
    fn a_moving_list_says_nothing() {
        let (mut s, mut owned) = (RelicSession::new(), OwnedRelics::new());
        for _ in 0..10 {
            s.observe(&mut owned, &[(key(), ObsKind::Count(2))], false);
        }
        assert!(owned.is_empty());
        // Nor do those reads count for anything once it stops.
        s.observe(&mut owned, &[(key(), ObsKind::Count(21))], true);
        s.observe(&mut owned, &[(key(), ObsKind::Count(21))], true);
        assert_eq!(count(&owned), Some(21));
        for _ in 0..10 {
            s.observe(&mut owned, &[(key(), ObsKind::Unowned)], false);
        }
        assert_eq!(count(&owned), Some(21));
    }

    #[test]
    fn an_agreed_eye_icon_removes_the_relic() {
        let (mut s, mut owned) = (RelicSession::new(), OwnedRelics::new());
        wf_relic::apply_confirmed_count(&mut owned, "Axi B3", Refinement::Intact, 5, Source::Ocr);
        s.observe(&mut owned, &[(key(), ObsKind::Unowned)], true);
        assert!(s.observe(&mut owned, &[(key(), ObsKind::Unowned)], true));
        assert!(owned.is_empty());
    }

    #[test]
    fn a_mem_scanned_count_takes_eight_agreeing_frames_to_overwrite() {
        let (mut s, mut owned) = (RelicSession::new(), OwnedRelics::new());
        wf_relic::apply_confirmed_count(&mut owned, "Axi B3", Refinement::Intact, 9, Source::MemScan);
        for _ in 0..7 {
            assert!(!s.observe(&mut owned, &[(key(), ObsKind::Count(5))], true));
        }
        assert_eq!(count(&owned), Some(9));
        assert!(s.observe(&mut owned, &[(key(), ObsKind::Count(5))], true));
        assert_eq!(count(&owned), Some(5));
    }

    #[test]
    fn a_count_whose_save_failed_is_applied_again() {
        let (mut s, mut lost) = (RelicSession::new(), OwnedRelics::new());
        for _ in 0..2 {
            s.observe(&mut lost, &[(key(), ObsKind::Count(5))], true);
        }
        s.save_failed();
        let mut on_disk = OwnedRelics::new();
        assert!(s.observe(&mut on_disk, &[(key(), ObsKind::Count(5))], true));
        assert_eq!(count(&on_disk), Some(5));
    }

    #[test]
    fn parts_follow_the_same_two_and_eight_frame_bars() {
        let part = PrimePart { prime: "Ember Prime".into(), part: "Systems".into() };
        let (mut s, mut owned) = (PartSession::new(), OwnedPrimeParts::new());
        let frame = |n| [(part.clone(), ObsKind::Count(n))];
        assert!(!s.observe(&mut owned, &frame(2)));
        assert!(s.observe(&mut owned, &frame(2)));

        owned_parts::apply_count(&mut owned, &part, 9, Source::MemScan);
        let mut s = PartSession::new();
        for _ in 0..7 {
            assert!(!s.observe(&mut owned, &frame(4)));
        }
        assert!(s.observe(&mut owned, &frame(4)));
        assert_eq!(owned_parts::source(&owned, &part), Some(Source::Ocr));
    }
}

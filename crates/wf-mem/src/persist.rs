//! Turn one downloaded inventory payload into the saved owned inventory: the
//! single transaction behind both `wf-lite mem-scan` and `wf-browse`'s Scan
//! Memory button.
//!
//! [`save_inventory`] loads each name catalogue, decodes the payload with it,
//! and hands the result to [`wf_relic::OwnedInventory`]. The three sections
//! (rivens, relics, Prime Parts) are independent: one failing never costs the
//! others, because the payload can't be fetched again for
//! [`crate::SCAN_COOLDOWN`]. Callers only render the [`SectionReport`]s.


use anyhow::{Context, Result};
use wf_data::cache::Origin;
use wf_relic::{OwnedInventory, PartQuantities, RelicNameIndex, RivenCatalogue};

use crate::owned_parts::OwnedPartsState;
use crate::RivenState;


/// One independently saved part of the inventory, in the order it's saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Rivens,
    Relics,
    Parts,
}

/// What a successfully saved section changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Saved {
    /// Entries written from the payload.
    pub written: usize,
    /// Payload entries that couldn't be named, so weren't written. For
    /// [`Section::Parts`] this is mostly ordinary non-Prime gear, not a gap.
    pub undecoded: usize,
    /// Previously saved entries kept because the catalogue doesn't know them,
    /// so their absence from the scan proves nothing.
    pub kept: usize,
}

/// How one [`Section`] went.
#[derive(Debug)]
pub struct SectionReport {
    pub section: Section,
    /// `Err` leaves whatever was saved before untouched.
    pub outcome: Result<Saved>,
    /// Where the name catalogue came from, if it loaded.
    pub catalogue: Option<Origin>,
}

impl SectionReport {
    /// One human-readable line, for a status label or the terminal.
    pub fn line(&self) -> String {
        let saved = match &self.outcome {
            Ok(saved) => saved,
            Err(e) => {
                let what = match self.section {
                    Section::Rivens => "rivens",
                    Section::Relics => "relics",
                    Section::Parts => "Prime Parts",
                };
                return format!("{what} not updated: {e:#}");
            }
        };
        let mut line = match self.section {
            Section::Rivens => format!("{} rivens", saved.written),
            Section::Relics => format!("{} relic entries", saved.written),
            Section::Parts => format!("{} Prime Parts", saved.written),
        };
        match (self.section, saved.undecoded) {
            (Section::Parts, n) => line.push_str(&format!(" ({n} non-Prime items skipped)")),
            (_, 0) => {}
            (_, n) => line.push_str(&format!(" ({n} undecoded)")),
        }
        if saved.kept > 0 {
            line.push_str(&format!(", {} older entries kept (not in the name catalogue)", saved.kept));
        }
        line
    }
}

/// Decode `raw` — a body from [`crate::scan_and_fetch`] — and save it to
/// `inventory`. `on_start` is called as each section begins and `on_done` with
/// its report; the reports are also returned, in order.
pub async fn save_inventory(
    client: &reqwest::Client,
    raw: &str,
    inventory: &OwnedInventory,
    on_start: &(dyn Fn(Section) + Send + Sync),
    on_done: &(dyn Fn(&SectionReport) + Send + Sync),
) -> Vec<SectionReport> {
    let mut reports = Vec::new();
    let mut finish = |section, outcome: Result<Saved>, catalogue| {
        if let Err(e) = &outcome {
            tracing::warn!("mem-scan: {section:?} not updated: {e:#}");
        }
        let report = SectionReport { section, outcome, catalogue };
        on_done(&report);
        reports.push(report);
    };

    on_start(Section::Rivens);
    let (outcome, origin) =
        with_catalogue(RivenCatalogue::load_cached_with_origin(client).await, |c| {
            save_rivens(raw, c, inventory)
        });
    finish(Section::Rivens, outcome, origin);

    on_start(Section::Relics);
    let (outcome, origin) =
        with_catalogue(RelicNameIndex::load_cached_with_origin(client).await, |names| {
            save_relics(raw, names, inventory)
        });
    finish(Section::Relics, outcome, origin);

    on_start(Section::Parts);
    let (outcome, origin) =
        with_catalogue(PartQuantities::load_cached_with_origin(client).await, |q| {
            save_parts(raw, q, inventory)
        });
    finish(Section::Parts, outcome, origin);

    reports
}

/// Run `save` with a loaded catalogue; without one nothing can be decoded, so
/// nothing is saved.
fn with_catalogue<C>(
    loaded: Result<(C, Origin)>,
    save: impl FnOnce(&C) -> Result<Saved>,
) -> (Result<Saved>, Option<Origin>) {
    match loaded {
        Ok((catalogue, origin)) => (save(&catalogue), Some(origin)),
        Err(e) => (Err(e.context("name catalogue unavailable")), None),
    }
}

/// Fail unless the payload carries `field` as a list. The parsers read a
/// missing field as an empty one; here that would turn an error body or a
/// changed API into "the player owns nothing".
fn require_list(raw: &str, field: &str) -> Result<()> {
    require_lists(raw, &[field])
}

fn require_lists(raw: &str, fields: &[&str]) -> Result<()> {
    let payload: serde_json::Value = serde_json::from_str(raw).context("inventory isn't valid JSON")?;
    for field in fields {
        let present = payload.get(*field).is_some_and(serde_json::Value::is_array);
        anyhow::ensure!(present, "DE's inventory response has no {field} list");
    }
    Ok(())
}

fn save_relics(raw: &str, names: &RelicNameIndex, inventory: &OwnedInventory) -> Result<Saved> {
    require_list(raw, "MiscItems")?;
    let state = crate::parse_owned_relics(raw)?;
    let snapshot: Vec<_> = state
        .relics
        .iter()
        .filter_map(|r| {
            let id = names.lookup(&r.item_type)?;
            Some((id.display(), wf_relic::Refinement::from_label(&id.refinement)?, r.item_count))
        })
        .collect();
    let kept = inventory.replace_relics(&snapshot, names)?;
    Ok(Saved { written: snapshot.len(), undecoded: state.relics.len() - snapshot.len(), kept })
}

fn save_parts(raw: &str, quantities: &PartQuantities, inventory: &OwnedInventory) -> Result<Saved> {
    require_list(raw, "MiscItems")?;
    let state = crate::parse_owned_parts(raw)?;
    let (snapshot, undecoded) = parts_snapshot(&state, quantities);
    let kept = inventory.replace_parts(&snapshot, quantities)?;
    Ok(Saved { written: snapshot.len(), undecoded, kept })
}

fn save_weapon_names(raw: &str, catalogue: &RivenCatalogue, inventory: &OwnedInventory) -> Result<()> {
    require_lists(raw, &["LongGuns", "Pistols", "Melee"])?;
    let equipment = crate::parse_owned_equipment(raw)?;
    let names = equipment.items.into_iter()
        .filter(|item| item.item_count > 0)
        .filter_map(|item| catalogue.weapon(&item.item_type).map(|w| w.name))
        .collect();
    inventory.replace_known_weapons(&names)
}

fn save_rivens(raw: &str, catalogue: &RivenCatalogue, inventory: &OwnedInventory) -> Result<Saved> {
    require_list(raw, "Upgrades")?;
    let (snapshot, undecoded) = rivens_snapshot(&crate::parse_rivens(raw)?, catalogue);
    let written = snapshot.len();
    let kept = inventory.replace_rivens(snapshot, catalogue)?;
    if !catalogue.is_empty() {
        if let Err(error) = save_weapon_names(raw, catalogue, inventory) {
            tracing::warn!("weapon preferences unchanged: {error:#}");
        }
    }
    Ok(Saved { written, undecoded, kept })
}

/// Decode `state`'s raw entries into one `(PrimePart, count)` per distinct
/// part, plus how many raw entries weren't a recognized Prime Part. Several
/// raw entries can name the same part — a built Systems (`MiscItems[]`) and
/// an unbuilt Systems Blueprint (`Recipes[]`) both count as owning Systems —
/// so their counts are summed rather than letting the last one win.
fn parts_snapshot(
    state: &OwnedPartsState,
    quantities: &wf_relic::PartQuantities,
) -> (Vec<(wf_relic::PrimePart, u32)>, usize) {
    let mut snapshot: Vec<(wf_relic::PrimePart, u32)> = Vec::new();
    let mut skipped = 0usize;
    for p in &state.parts {
        match quantities.part_for_item_type(&p.item_type) {
            Some(pp) => match snapshot.iter_mut().find(|(q, _)| *q == pp) {
                Some((_, n)) => *n = n.saturating_add(p.item_count),
                None => snapshot.push((pp, p.item_count)),
            },
            None => skipped += 1,
        }
    }
    (snapshot, skipped)
}

/// Decode every Unveiled riven, plus how many had an unrecognized weapon.
/// Veiled rivens (no weapon yet) are ordinary state, not a decode gap, so they
/// aren't counted.
fn rivens_snapshot(state: &RivenState, catalogue: &RivenCatalogue) -> (Vec<wf_relic::DecodedRiven>, usize) {
    let raw_stats = |stats: &[crate::RivenStat]| -> Vec<wf_relic::RivenRawStat> {
        stats.iter().map(|s| wf_relic::RivenRawStat { tag: s.tag.clone(), value: s.value }).collect()
    };
    let mut snapshot = Vec::new();
    let mut undecoded = 0usize;
    for r in &state.rivens {
        let Some(weapon_unique_name) = r.weapon_unique_name.as_deref() else { continue };
        let decoded = wf_relic::decode_riven(
            wf_relic::RivenRawRiven {
                weapon_unique_name,
                polarity: r.polarity.clone(),
                mastery_req: r.mastery_req,
                rank: r.rank,
                rerolls: r.rerolls,
                buffs: &raw_stats(&r.buffs),
                curses: &raw_stats(&r.curses),
            },
            catalogue,
        );
        match decoded {
            Some(riven) => snapshot.push(riven),
            None => undecoded += 1,
        }
    }
    (snapshot, undecoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owned_parts::OwnedPartRaw;

    #[test]
    fn parts_snapshot_sums_a_built_part_and_its_unbuilt_blueprint() {
        let quantities = wf_relic::PartQuantities::from_unique_entries_for_test(vec![
            ("/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeBlueprint", "Citrine Prime", "Blueprint", 1),
            ("/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeSystemsComponent", "Citrine Prime", "Systems", 1),
        ]);
        let raw = |t: &str, n| OwnedPartRaw { item_type: format!("/Lotus/Types/Recipes/WarframeRecipes/{t}"), item_count: n };
        let state = OwnedPartsState {
            parts: vec![
                raw("CitrinePrimeSystemsComponent", 1),
                raw("CitrinePrimeSystemsBlueprint", 2),
                raw("CitrinePrimeBlueprint", 1),
                raw("AshChassisBlueprint", 1),
            ],
        };
        let (snapshot, skipped) = parts_snapshot(&state, &quantities);
        let pp = |part: &str| wf_relic::PrimePart { prime: "Citrine Prime".to_string(), part: part.to_string() };
        assert_eq!(snapshot, vec![(pp("Systems"), 3), (pp("Blueprint"), 1)]);
        assert_eq!(skipped, 1);
    }

    fn scratch(tag: &str) -> (std::path::PathBuf, OwnedInventory) {
        let dir = std::env::temp_dir().join(format!("wf-mem-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (dir.clone(), OwnedInventory::at(wf_data::cache::Store::at(dir)))
    }

    fn axi_names() -> RelicNameIndex {
        let identity = wf_relic::RelicIdentity {
            tier: "Axi".into(),
            code: "B3".into(),
            refinement: "Intact".into(),
        };
        RelicNameIndex::from_entries_for_test(vec![(
            "/Lotus/Types/Game/Projections/T4VoidProjectionIvaraPrimeBBronze".into(),
            identity,
        )])
    }

    #[test]
    fn a_payload_is_saved_and_its_undecodable_entries_are_reported() {
        let (dir, inventory) = scratch("save");
        let raw = r#"{"MiscItems":[
            {"ItemType":"/Lotus/Types/Game/Projections/T4VoidProjectionIvaraPrimeBBronze","ItemCount":3},
            {"ItemType":"/Lotus/Types/Game/Projections/T4VoidProjectionBrandNewABronze","ItemCount":1}
        ]}"#;
        let saved = save_relics(raw, &axi_names(), &inventory).unwrap();
        assert_eq!(saved, Saved { written: 1, undecoded: 1, kept: 0 });
        let relics = inventory.relics().unwrap().value;
        assert_eq!(wf_relic::owned_counts(&relics).get("Axi B3"), Some(&3));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_payload_without_an_item_list_is_an_error_not_an_empty_inventory() {
        let (dir, inventory) = scratch("no-list");
        let owned = r#"{"MiscItems":[
            {"ItemType":"/Lotus/Types/Game/Projections/T4VoidProjectionIvaraPrimeBBronze","ItemCount":3}
        ]}"#;
        save_relics(owned, &axi_names(), &inventory).unwrap();
        assert!(save_relics(r#"{"error":"maintenance"}"#, &axi_names(), &inventory).is_err());
        assert_eq!(inventory.relics().unwrap().value.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_section_says_nothing_was_updated() {
        let (outcome, catalogue) =
            with_catalogue::<()>(Err(anyhow::anyhow!("HTTP 503")), |_| unreachable!());
        let report = SectionReport { section: Section::Relics, outcome, catalogue };
        assert_eq!(report.line(), "relics not updated: name catalogue unavailable: HTTP 503");
    }

    #[test]
    fn only_scanned_catalogue_weapons_are_saved_and_partial_payloads_preserve_them() {
        let (dir, inventory) = scratch("weapon-names");
        let catalogue = RivenCatalogue::from_parts_for_test(vec![("shotgun".into(), wf_relic::WeaponRivenInfo {
            name: "Strun Prime".into(),
            disposition: 4,
            omega_attenuation: 1.2,
            mod_category: wf_relic::RivenModCategory::Shotgun,
        })], vec![]);
        let raw = r#"{"LongGuns":[{"ItemType":"shotgun"},{"ItemType":"unknown"}],"Pistols":[],"Melee":[]}"#;
        save_weapon_names(raw, &catalogue, &inventory).unwrap();
        assert!(save_weapon_names("{}", &catalogue, &inventory).is_err());
        assert_eq!(inventory.known_weapons(), ["Strun Prime".to_owned()].into());
        std::fs::remove_dir_all(dir).unwrap();
    }

}

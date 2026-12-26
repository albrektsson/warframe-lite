//! `wf-lite mem-scan`: fetch the inventory via the running game's session, save it, and print it.

use anyhow::Result;
use wf_data::config::Config;

use crate::catalogues::{load_quantities, mastery_with};

/// Read the live Warframe process's memory for the session authz, echo it
/// once to DE's inventory endpoint, and print the parsed Foundry state (see
/// `wf_mem`'s docs and ADR-0001/ADR-0013). Running this subcommand at all
/// **is** the map's required in-the-moment consent — no separate interactive
/// prompt. A failed marker scan, a failed API call, or a missing
/// `CAP_SYS_PTRACE`/`ptrace_scope` capability each surface as a single clear
/// error from `wf_mem` (see `process.rs`/`inventory.rs`) — no retry, printed
/// once by `main`'s top-level `Result` handling.
pub(crate) async fn mem_scan_cmd(config: &Config) -> Result<()> {
    let client = wf_data::http_client();
    let raw = wf_mem::scan_and_fetch(&client, config.account_id.as_deref()).await?;

    // Saved before anything is printed: the payload can't be fetched again for
    // `SCAN_COOLDOWN`, so no display problem may cost it.
    println!("\n== mem-scan: Saved ==");
    let reports = wf_mem::save_inventory(
        &client,
        &raw,
        &wf_relic::OwnedInventory::open(),
        &|_| {},
        &|report| println!("  {}", report.line()),
    )
    .await;

    println!("\n== mem-scan: Foundry ==");
    let foundry = wf_mem::parse_foundry(&raw)?;
    print_foundry(&foundry);

    println!("\n== mem-scan: Rivens ==");
    let rivens = wf_mem::parse_rivens(&raw)?;
    print_rivens(&rivens);

    println!("\n== mem-scan: Relics (LevelKeys) ==");
    let level_keys = wf_mem::parse_level_keys(&raw)?;
    print_level_keys(&level_keys);

    println!("\n== mem-scan: Equipment ==");
    let equipment = wf_mem::parse_owned_equipment(&raw)?;
    print_owned_equipment(&equipment);

    println!("\n== mem-scan: Owned Relics (MiscItems VoidProjection) ==");
    let relics = wf_mem::parse_owned_relics(&raw)?;
    let relic_names = load_relic_names(&client).await;
    print_owned_relics(&relics, &relic_names);

    println!("\n== mem-scan: Owned Parts (MiscItems built components) ==");
    let parts = wf_mem::parse_owned_parts(&raw)?;
    print_owned_parts(&parts);

    println!("\n== mem-scan: Owned but Unmastered ==");
    let quantities = load_quantities(&client).await;
    let mastery = mastery_with(config, &client, &quantities).await;
    match mastery.unknown_because() {
        None => print_owned_but_unmastered(&owned_but_unmastered(&equipment, &mastery, &quantities)),
        Some(why) => println!("  unknown — {why}"),
    }

    // A non-zero exit is how the tray learns that part of the scan was lost.
    let failed: Vec<String> =
        reports.iter().filter(|r| r.outcome.is_err()).map(wf_mem::SectionReport::line).collect();
    anyhow::ensure!(failed.is_empty(), "{}", failed.join("; "));
    Ok(())
}

/// Print parsed Foundry state in the app's existing output style (cf.
/// `print_fissures`/`relics_cmd`) — aligned columns, not a raw JSON dump.
fn print_foundry(state: &wf_mem::FoundryState) {
    if state.pending.is_empty() && state.recipes.is_empty() {
        println!("  Foundry is empty — no builds in progress, no blueprints on hand");
        return;
    }

    if !state.pending.is_empty() {
        println!("  in progress ({}):", state.pending.len());
        for b in &state.pending {
            println!(
                "    {:<32} x{:<3} {}",
                readable_item_name(&b.item_type),
                b.item_count,
                b.completion.map(foundry_eta).unwrap_or_else(|| "—".to_string())
            );
        }
    }

    if !state.recipes.is_empty() {
        println!("  blueprints on hand ({}):", state.recipes.len());
        for r in &state.recipes {
            println!("    {:<32} x{}", readable_item_name(&r.item_type), r.item_count);
        }
    }
}

/// Print parsed Riven state in the app's existing output style (cf.
/// `print_foundry`) — aligned columns, not a raw JSON dump. Plain fused mods
/// never reach here (`wf_mem::parse_rivens` drops those — see its module
/// doc); a still-veiled riven does, with no weapon resolved yet.  `Value`s
/// inside `buffs`/`curses` are DE's encoded roll ints, not displayable
/// percentages (see `wf_mem::riven`'s module doc for why this crate doesn't
/// decode them) — only each stat's `Tag` name is shown, since that's what's
/// actually comparable against the riven's in-game stat lines.
fn print_rivens(state: &wf_mem::RivenState) {
    if state.rivens.is_empty() {
        println!("  no rivens found");
        return;
    }

    println!("  rivens ({}):", state.rivens.len());
    for r in &state.rivens {
        let weapon = r
            .weapon_unique_name
            .as_deref()
            .map(readable_item_name)
            .unwrap_or_else(|| "veiled".to_string());
        let rank = r.rank.map(|v| format!("{v}/8")).unwrap_or_else(|| "—".to_string());
        let mastery = r.mastery_req.map(|v| format!("MR{v}")).unwrap_or_else(|| "—".to_string());
        let rerolls = r.rerolls.map(|v| v.to_string()).unwrap_or_else(|| "—".to_string());
        println!(
            "    {:<32} {:<28} rank {:<4} {:<5} rerolls {}",
            readable_item_name(&r.item_type),
            weapon,
            rank,
            mastery,
            rerolls
        );
        if !r.buffs.is_empty() || !r.curses.is_empty() {
            let tags = |stats: &[wf_mem::RivenStat]| -> String {
                if stats.is_empty() {
                    "—".to_string()
                } else {
                    stats.iter().map(|s| s.tag.as_str()).collect::<Vec<_>>().join(", ")
                }
            };
            println!("      buffs: {}   curses: {}", tags(&r.buffs), tags(&r.curses));
        }
    }
}

/// Print raw `LevelKeys[]` state in the app's existing output style (cf.
/// `print_foundry`) — aligned columns, not a raw JSON dump. This is a raw
/// exposure only (see `wf_mem::level_keys`'s module doc): no refinement
/// decoding, no dedup against the existing OCR-based Seen/Confirmed relic
/// scan (ADR-0009) — that pipeline is untouched and out of scope here.
fn print_level_keys(state: &wf_mem::LevelKeyState) {
    if state.level_keys.is_empty() {
        println!("  no LevelKeys entries found");
        return;
    }

    println!("  entries ({}):", state.level_keys.len());
    for k in &state.level_keys {
        println!("    {:<32} x{}", readable_item_name(&k.item_type), k.item_count);
    }
}

/// Print raw owned-equipment state in the app's existing output style (cf.
/// `print_level_keys`) — aligned columns, grouped by equipment category, not
/// a raw JSON dump. This is a raw ownership exposure only (see
/// `wf_mem::equipment`'s module doc): no cross-reference against `MasterySet`
/// here — see `owned_but_unmastered`/`print_owned_but_unmastered` for that
/// pairing (#65), rendered as its own section.
fn print_owned_equipment(state: &wf_mem::OwnedEquipment) {
    if state.items.is_empty() {
        println!("  no owned equipment found");
        return;
    }

    println!("  {} items owned:", state.items.len());
    for category in wf_mem::EquipmentCategory::ALL {
        let items: Vec<_> =
            state.items.iter().filter(|i| i.category == category).collect();
        if items.is_empty() {
            continue;
        }
        println!("  {} ({}):", category.label(), items.len());
        for item in items {
            println!("    {:<32} x{}", readable_item_name(&item.item_type), item.item_count);
        }
    }
}

/// Print owned-relic state in the app's existing output style (cf.
/// `print_level_keys`) — aligned columns, not a raw JSON dump. Each entry is
/// decoded to its player-facing tier/code/refinement (e.g. "Axi B3
/// (Intact)") via `relic_names`; an entry `relic_names` doesn't recognize
/// (fetch failure, or a genuinely new/unlisted relic) falls back to the raw
/// internal name rather than being dropped — an undecoded entry still shows
/// the player *has* it, just not resolved to a code yet. Still no dedup
/// against the existing OCR-based Seen/Confirmed relic scan (ADR-0009) — that
/// pipeline is untouched and out of scope here.
fn print_owned_relics(state: &wf_mem::OwnedRelicState, relic_names: &wf_relic::RelicNameIndex) {
    if state.relics.is_empty() {
        println!("  no owned-relic entries found");
        return;
    }

    let mut decoded: Vec<(wf_relic::RelicIdentity, &wf_mem::OwnedRelic)> = Vec::new();
    let mut undecoded: Vec<&wf_mem::OwnedRelic> = Vec::new();
    for r in &state.relics {
        match relic_names.lookup(&r.item_type) {
            Some(id) => decoded.push((id.clone(), r)),
            None => undecoded.push(r),
        }
    }
    decoded.sort_by(|(a, _), (b, _)| a.sort_key().cmp(&b.sort_key()));
    undecoded.sort_by(|a, b| a.item_type.cmp(&b.item_type));

    println!("  entries ({}):", state.relics.len());
    for (id, r) in &decoded {
        println!("    {:<24} ({:<11}) x{}", id.display(), id.refinement, r.item_count);
    }
    for r in undecoded {
        println!("    {:<24} {:<13}x{}", readable_item_name(&r.item_type), "(undecoded)", r.item_count);
    }
}

/// Print raw owned-part state in the app's existing output style (cf.
/// `print_level_keys`) — aligned columns, not a raw JSON dump. This is a raw
/// exposure only (see `wf_mem::owned_parts`'s module doc, mirroring #64's
/// `print_owned_relics` before its own #67 decode step): no `(FrameOrWeapon,
/// Part)` split, no `Helmet` -> `Neuroptics` rename, no catalogue
/// cross-reference or `owned-prime-parts.json` wiring — that's #81.
fn print_owned_parts(state: &wf_mem::OwnedPartsState) {
    if state.parts.is_empty() {
        println!("  no owned-part entries found");
        return;
    }

    println!("  entries ({}):", state.parts.len());
    for p in &state.parts {
        println!("    {:<32} x{}", readable_item_name(&p.item_type), p.item_count);
    }
}

/// Owned equipment (#62's raw ownership set) that `catalogue` knows as a
/// Prime and isn't yet mastered per `mastery` (#61's cross-reference,
/// surfacing what `XPInfo`-based mastery can't see: a freshly-built,
/// still-rank-0 Prime). Non-Prime equipment is out of scope.
fn owned_but_unmastered<'a>(
    equipment: &'a wf_mem::OwnedEquipment,
    mastery: &wf_relic::MasterySet,
    catalogue: &wf_relic::PartQuantities,
) -> Vec<&'a wf_mem::OwnedItem> {
    equipment
        .items
        .iter()
        .filter(|item| catalogue.prime_at(&item.item_type).is_some())
        .filter(|item| !mastery.is_mastered_by_path(&item.item_type))
        .collect()
}

/// Print the owned-but-unmastered cross-reference in the app's existing
/// output style (cf. `print_level_keys`).
fn print_owned_but_unmastered(items: &[&wf_mem::OwnedItem]) {
    if items.is_empty() {
        println!("  none — every owned Prime is already mastered");
        return;
    }
    println!("  {} owned Prime(s) not yet mastered:", items.len());
    for item in items {
        println!("    {:<32} x{}", readable_item_name(&item.item_type), item.item_count);
    }
}

/// DE's public API exposes no display name for these internal paths, so this
/// is the best a CLI can do without a full item catalogue lookup: take the
/// last `/`-separated segment and split it on camelCase boundaries, e.g.
/// `/Lotus/Types/Recipes/Weapons/LatoPrimeBlueprint` -> "Lato Prime Blueprint".
fn readable_item_name(item_type: &str) -> String {
    let leaf = item_type.rsplit('/').next().unwrap_or(item_type);
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in leaf.chars() {
        if c.is_uppercase() && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// Time remaining until a Foundry build's `CompletionDate`, formatted like
/// `worldstate::Fissure::eta`.
fn foundry_eta(completion: time::OffsetDateTime) -> String {
    format_remaining(completion - time::OffsetDateTime::now_utc())
}

/// "now" once the duration has elapsed, else the two most significant units
/// (mirrors `worldstate::format_duration`'s convention).
fn format_remaining(d: time::Duration) -> String {
    let secs = d.whole_seconds();
    if secs <= 0 {
        return "now".to_string();
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// Best-effort raw-owned-relic-name → player-facing-identity lookup (see
/// [`wf_relic::RelicNameIndex`]): an empty index (owned relics shown
/// undecoded, see `print_owned_relics`) is returned if the WFCD name
/// catalogue can't be loaded, so `mem-scan` still runs.
async fn load_relic_names(client: &reqwest::Client) -> wf_relic::RelicNameIndex {
    match wf_relic::RelicNameIndex::load_cached(client).await {
        Ok(index) => index,
        Err(e) => {
            tracing::warn!("relic name index load failed ({e:#}); owned relics shown undecoded");
            wf_relic::RelicNameIndex::empty()
        }
    }
}

#[cfg(test)]
mod mem_scan_tests {
    use super::*;

    #[test]
    fn readable_item_name_splits_the_leaf_path_segment_on_camel_case() {
        assert_eq!(
            readable_item_name("/Lotus/Types/Recipes/Weapons/LatoPrimeBlueprint"),
            "Lato Prime Blueprint"
        );
        assert_eq!(
            readable_item_name(
                "/Lotus/Types/Recipes/WeaponParts/AkstilettoPrimeReceiverBlueprint"
            ),
            "Akstiletto Prime Receiver Blueprint"
        );
    }

    #[test]
    fn format_remaining_reports_now_for_an_elapsed_or_zero_duration() {
        assert_eq!(format_remaining(time::Duration::seconds(0)), "now");
        assert_eq!(format_remaining(time::Duration::seconds(-10)), "now");
    }

    #[test]
    fn format_remaining_reports_minutes_under_an_hour() {
        assert_eq!(format_remaining(time::Duration::minutes(5)), "5m");
    }

    #[test]
    fn format_remaining_reports_hours_and_minutes_past_the_hour_mark() {
        assert_eq!(format_remaining(time::Duration::minutes(125)), "2h 5m");
    }

    #[test]
    fn format_remaining_reports_days_and_hours_past_the_day_mark() {
        assert_eq!(format_remaining(time::Duration::hours(50)), "2d 2h");
    }

    fn owned(item_type: &str) -> wf_mem::OwnedItem {
        wf_mem::OwnedItem {
            category: wf_mem::EquipmentCategory::Warframes,
            item_type: item_type.to_string(),
            item_count: 1,
        }
    }

    fn catalogue() -> wf_relic::PartQuantities {
        wf_relic::PartQuantities::from_paths_for_test(vec![(
            "/Lotus/Powersuits/Excalibur/ExcaliburPrimeSuit",
            "Excalibur Prime",
        )])
    }

    #[test]
    fn owned_but_unmastered_keeps_an_owned_prime_below_the_mastery_cap() {
        let equipment = wf_mem::OwnedEquipment {
            items: vec![owned("/Lotus/Powersuits/Excalibur/ExcaliburPrimeSuit")],
        };
        let mastery = wf_relic::MasterySet::of_primes_for_test(&[]); // nothing mastered

        let gaps = owned_but_unmastered(&equipment, &mastery, &catalogue());
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].item_type, "/Lotus/Powersuits/Excalibur/ExcaliburPrimeSuit");
    }

    #[test]
    fn owned_but_unmastered_drops_an_already_mastered_prime() {
        let equipment = wf_mem::OwnedEquipment {
            items: vec![owned("/Lotus/Powersuits/Excalibur/ExcaliburPrimeSuit")],
        };
        let mastery = wf_relic::MasterySet::from_xp([(
            "/Lotus/Powersuits/Excalibur/ExcaliburPrimeSuit".to_string(),
            900_000,
        )], &catalogue());

        assert!(owned_but_unmastered(&equipment, &mastery, &catalogue()).is_empty());
    }

    #[test]
    fn owned_but_unmastered_ignores_non_prime_equipment() {
        let equipment =
            wf_mem::OwnedEquipment { items: vec![owned("/Lotus/Powersuits/Volt/VoltSuit")] };
        let mastery = wf_relic::MasterySet::of_primes_for_test(&[]);

        assert!(owned_but_unmastered(&equipment, &mastery, &catalogue()).is_empty());
    }
}

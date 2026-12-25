//! Per-Prime-Part build quantities (e.g. Afuris Prime needs 2 Barrel) from
//! WFCD `warframe-items` — a second, separate WFCD dataset from
//! `warframe-drop-data` (see ADR-0011): the relic drop tables carry reward
//! names and rarities, but not how many of each a build recipe needs.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::prime_part::PrimePart;

const BASE: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json";
// `-v5`: entries also carry the built Prime's own path, which mastery is
// matched by (see `PartQuantities::prime_at`).
// `-v4`: entries now carry each part's WFCD `uniqueName` (see
// `PartQuantities::part_for_item_type`) — bump so a v3 cache, which has none,
// isn't served for up to a week with mem-scan blueprint decoding silently
// failing. (`-v3` dropped non-tradable
// resource components like Orokin Cell.)
const CACHE_FILE: &str = "part-quantities-v5.json";

/// Per-category files that carry Prime items today. Fetched individually
/// rather than the much larger combined `All.json` (~54.5MB vs a few MB per
/// category — see ADR-0011). `Pets` and `Arch-Melee` were added for the
/// Equipment category-tree view (issue #42's research): `Pets` is the only
/// source of live Kubrow/Kavat/Moa companions, absent from every other
/// dataset this app fetches.
const CATEGORIES: &[&str] = &[
    "Warframes",
    "Primary",
    "Secondary",
    "Melee",
    "Sentinels",
    "SentinelWeapons",
    "Archwing",
    "Arch-Gun",
    "Arch-Melee",
    "Pets",
];

/// WFinfo's own Equipment-window grouping for a built Prime (issue #42's
/// research). Keyed off which WFCD `warframe-items` source file a Prime was
/// parsed from ([`category_for_file`]), not any in-record field — warframe.market's
/// tags can't cleanly distinguish Companion sub-cases, and `SentinelWeapons.json`
/// mislabels its own in-record category. `Other` is the fallback for a Prime
/// WFCD hasn't filed under any of the six buckets (Deimos modular companions,
/// Necramechs) — never guessed into the wrong bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EquipmentCategory {
    Warframe,
    Primary,
    Secondary,
    Melee,
    Archwing,
    Companion,
    Other,
}

impl EquipmentCategory {
    /// Display label, matching WFinfo's own Equipment window headings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Warframe => "Warframe",
            Self::Primary => "Primary",
            Self::Secondary => "Secondary",
            Self::Melee => "Melee",
            Self::Archwing => "Archwing",
            Self::Companion => "Companion",
            Self::Other => "Other",
        }
    }
}

/// Fixed display order for the Equipment tree's category level — WFinfo's own
/// order, unaffected by the Mastery tab's Alphabetical/Unmastered-first sort
/// (which applies *within* a category instead, per the design ticket).
/// `Other` trails every WFinfo category since it's a fallback bucket WFinfo
/// itself has no equivalent for.
pub const CATEGORY_ORDER: [EquipmentCategory; 7] = [
    EquipmentCategory::Warframe,
    EquipmentCategory::Primary,
    EquipmentCategory::Secondary,
    EquipmentCategory::Melee,
    EquipmentCategory::Archwing,
    EquipmentCategory::Companion,
    EquipmentCategory::Other,
];

/// Which [`EquipmentCategory`] a WFCD `warframe-items` source file's Primes
/// belong to. `Archwing`/`Arch-Gun`/`Arch-Melee` collapse into one Archwing
/// bucket, `Sentinels`/`SentinelWeapons`/`Pets` into one Companion bucket —
/// both confirmed against the reference WFinfo screenshot, which shows no
/// sub-grouping within either.
fn category_for_file(file: &str) -> EquipmentCategory {
    match file {
        "Warframes" => EquipmentCategory::Warframe,
        "Primary" => EquipmentCategory::Primary,
        "Secondary" => EquipmentCategory::Secondary,
        "Melee" => EquipmentCategory::Melee,
        "Archwing" | "Arch-Gun" | "Arch-Melee" => EquipmentCategory::Archwing,
        "Sentinels" | "SentinelWeapons" | "Pets" => EquipmentCategory::Companion,
        _ => EquipmentCategory::Other,
    }
}

/// One resolved (Built prime, Prime Part) build quantity, the cached/testable
/// unit `PartQuantities` is built from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    prime: String,
    part: String,
    quantity: u32,
    category: EquipmentCategory,
    /// DE's internal name for this part as WFCD lists it — the built
    /// component (`…/WarframeRecipes/CitrinePrimeHelmetComponent`), the
    /// weapon part (`…/WeaponParts/PrimeBoHandle`), or the main blueprint
    /// (`…/WarframeRecipes/CitrinePrimeBlueprint`). `None` for test entries
    /// and the older inline WFCD shape that carried no `uniqueName`.
    #[serde(default)]
    unique_name: Option<String>,
    /// DE's internal path for the built Prime itself, the same for each of its
    /// parts (`/Lotus/Powersuits/IronFrame/IronFramePrime`).
    #[serde(default)]
    prime_path: Option<String>,
}

/// Build-quantity lookup for Prime Parts, plus each Prime's WFinfo-style
/// equipment category. An absent quantity entry means "unknown", never "1" —
/// a missing quantity is shown as unknown rather than guessed (see
/// ADR-0011).
pub struct PartQuantities {
    map: HashMap<(String, String), u32>,
    categories: HashMap<String, EquipmentCategory>,
    by_unique_name: HashMap<String, PrimePart>,
    prime_by_path: HashMap<String, String>,
}

impl PartQuantities {
    fn new(entries: Vec<Entry>) -> Self {
        let categories = entries.iter().map(|e| (e.prime.clone(), e.category)).collect();
        let by_unique_name = entries
            .iter()
            .filter_map(|e| {
                let u = e.unique_name.clone()?;
                Some((u, PrimePart { prime: e.prime.clone(), part: e.part.clone() }))
            })
            .collect();
        let prime_by_path =
            entries.iter().filter_map(|e| Some((e.prime_path.clone()?, e.prime.clone()))).collect();
        let map = entries.into_iter().map(|e| ((e.prime, e.part), e.quantity)).collect();
        Self { map, categories, by_unique_name, prime_by_path }
    }

    /// An empty lookup — every [`Self::get`] call returns `None`. For tests
    /// and callers with no quantity data available yet.
    pub fn empty() -> Self {
        Self::new(Vec::new())
    }

    /// Build a lookup directly from `(prime, part, quantity)` triples, for
    /// tests elsewhere in the crate that need known quantities without going
    /// through a fetch. Every entry gets [`EquipmentCategory::Other`] — use
    /// [`Self::from_entries_with_category_for_test`] when the test cares
    /// about category grouping specifically.
    pub fn from_entries_for_test(entries: Vec<(String, String, u32)>) -> Self {
        Self::new(
            entries
                .into_iter()
                .map(|(prime, part, quantity)| Entry {
                    prime,
                    part,
                    quantity,
                    category: EquipmentCategory::Other,
                    unique_name: None,
                    prime_path: None,
                })
                .collect(),
        )
    }

    /// Like [`Self::from_entries_for_test`], but with an explicit category per
    /// entry — for tests exercising category grouping.
    pub fn from_entries_with_category_for_test(
        entries: Vec<(String, String, u32, EquipmentCategory)>,
    ) -> Self {
        Self::new(
            entries
                .into_iter()
                .map(|(prime, part, quantity, category)| Entry {
                    prime,
                    part,
                    quantity,
                    category,
                    unique_name: None,
                    prime_path: None,
                })
                .collect(),
        )
    }

    /// Like [`Self::from_entries_for_test`], but each entry also carries its
    /// WFCD `uniqueName` — for tests exercising
    /// [`Self::part_for_item_type`]'s exact internal-name lookup.
    pub fn from_unique_entries_for_test(entries: Vec<(&str, &str, &str, u32)>) -> Self {
        Self::new(
            entries
                .into_iter()
                .map(|(unique_name, prime, part, quantity)| Entry {
                    prime: prime.to_string(),
                    part: part.to_string(),
                    quantity,
                    category: EquipmentCategory::Other,
                    unique_name: Some(unique_name.to_string()),
                    prime_path: None,
                })
                .collect(),
        )
    }

    /// One Prime per `(internal path, name)`, for tests exercising
    /// [`Self::prime_at`].
    pub fn from_paths_for_test(primes: Vec<(&str, &str)>) -> Self {
        Self::new(
            primes
                .into_iter()
                .map(|(path, prime)| Entry {
                    prime: prime.to_string(),
                    part: "Blueprint".to_string(),
                    quantity: 1,
                    category: EquipmentCategory::Other,
                    unique_name: None,
                    prime_path: Some(path.to_string()),
                })
                .collect(),
        )
    }

    /// The Prime whose built item has internal path `item_type`, if any.
    pub fn prime_at(&self, item_type: &str) -> Option<&str> {
        self.prime_by_path.get(item_type).map(String::as_str)
    }

    /// Whether no Prime is known at all (the catalogue never loaded).
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// How many of `part` a full build requires, if known.
    pub fn get(&self, part: &PrimePart) -> Option<u32> {
        self.map.get(&(part.prime.clone(), part.part.clone())).copied()
    }

    /// Resolve an owned inventory entry's internal `item_type` to the
    /// [`PrimePart`] it is, by exact match against WFCD's `uniqueName`s —
    /// `None` for anything that isn't a known Prime Part (never guessed).
    ///
    /// Owning a part's blueprint counts as owning the part (the app doesn't
    /// model crafting), so each part is matched in both forms the inventory
    /// holds it in. Verified against DE's public `ExportRecipes` and every
    /// Prime in WFCD (1020/1020 forms, no collisions):
    ///
    /// - built (`MiscItems[]`) or main blueprint (`Recipes[]`): the WFCD
    ///   `uniqueName` itself;
    /// - unbuilt Warframe/Archwing part blueprint: `…Component` →
    ///   `…Blueprint` (`CitrinePrimeSystemsBlueprint`);
    /// - unbuilt weapon/Sentinel part blueprint: `uniqueName` + `Blueprint`
    ///   (`PrimeBoHandleBlueprint`).
    pub fn part_for_item_type(&self, item_type: &str) -> Option<PrimePart> {
        if let Some(pp) = self.by_unique_name.get(item_type) {
            return Some(pp.clone());
        }
        let stem = item_type.strip_suffix("Blueprint")?;
        self.by_unique_name
            .get(stem)
            .or_else(|| self.by_unique_name.get(&format!("{stem}Component")))
            .cloned()
    }

    /// Every known `(part label, build quantity)` pair for `prime` — the full
    /// component list independent of any relic drop table (see the module
    /// doc), the basis for a full-BOM view. Empty when `prime` isn't in the
    /// catalogue.
    pub fn parts_for(&self, prime: &str) -> Vec<(String, u32)> {
        self.map
            .iter()
            .filter(|((p, _), _)| p == prime)
            .map(|((_, part), &quantity)| (part.clone(), quantity))
            .collect()
    }

    /// Every distinct Prime name in this catalogue, sorted alphabetically.
    pub fn primes(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.map.keys().map(|(p, _)| p.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Whether `prime` is a known Prime item name in this catalogue — the
    /// test for which absences a mem-scan can vouch for (see
    /// [`crate::OwnedInventory`]).
    pub fn has_prime(&self, prime: &str) -> bool {
        self.map.keys().any(|(p, _)| p == prime)
    }

    /// The WFinfo-style equipment category `prime` was filed under, or
    /// [`EquipmentCategory::Other`] if `prime` isn't in this catalogue at all
    /// (never guessed into a real category — see ADR-0011's "unknown never
    /// guessed" precedent, applied here to category instead of quantity).
    pub fn category_for(&self, prime: &str) -> EquipmentCategory {
        self.categories.get(prime).copied().unwrap_or(EquipmentCategory::Other)
    }

    /// Fetch + cache (weekly TTL, stale-served on failure), mirroring
    /// [`crate::RelicIndex::load_cached`].
    pub async fn load_cached(client: &reqwest::Client, ttl: Duration) -> anyhow::Result<Self> {
        Ok(Self::load_cached_with_origin(client, ttl).await?.0)
    }

    /// [`Self::load_cached`], also reporting whether the data came from the
    /// local cache or a download (see [`wf_cache::load_or_fetch`]).
    pub async fn load_cached_with_origin(client: &reqwest::Client, ttl: Duration) -> anyhow::Result<(Self, wf_cache::Origin)> {
        let (data, origin) = wf_cache::load_or_fetch::<Vec<Entry>, _>(CACHE_FILE, ttl, || fetch(client)).await?;
        tracing::info!("part quantities: {}", origin.describe());
        Ok((Self::new(data), origin))
    }
}

#[derive(Debug, Deserialize)]
struct RawItem {
    name: String,
    #[serde(default, rename = "uniqueName")]
    unique_name: Option<String>,
    #[serde(default, rename = "isPrime")]
    is_prime: bool,
    #[serde(default)]
    components: Vec<RawComponent>,
}

/// WFCD moved each component's own fields (`name`, `tradable`, …) out of the
/// per-category files into a shared `Components.json`, leaving only
/// `uniqueName` + `itemCount` inline. The older fully-inline shape is still
/// accepted: an inline `name` wins, otherwise `unique_name` is looked up in
/// [`ComponentDefs`].
#[derive(Debug, Deserialize)]
struct RawComponent {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "uniqueName")]
    unique_name: Option<String>,
    #[serde(default, rename = "itemCount")]
    item_count: u32,
    /// True for an actual relic-sourced Prime Part (Barrel, Blueprint, …),
    /// false for a plain crafting resource entry (Orokin Cell, Circuits, …)
    /// that a build recipe also lists in `components`. WFCD tags every
    /// resource entry `"type": "Resource"` with empty `drops`, and every real
    /// Prime Part `tradable: true` with populated `drops` — perfectly
    /// correlated across the whole Prime catalogue, so this flag alone
    /// distinguishes them without needing to parse `drops` or `type`.
    #[serde(default)]
    tradable: bool,
}

/// One `Components.json` record — just the fields [`RawComponent`] used to
/// carry inline.
#[derive(Debug, Deserialize)]
struct RawComponentDef {
    #[serde(rename = "uniqueName")]
    unique_name: String,
    name: String,
    #[serde(default)]
    tradable: bool,
}

/// `Components.json`, keyed by `uniqueName` → (`name`, `tradable`). Plain
/// crafting resources (Orokin Cell and the like) aren't in that file at all,
/// so an unresolved component is dropped the same way a non-tradable one is.
type ComponentDefs = HashMap<String, (String, bool)>;

fn parse_component_defs(body: &str) -> anyhow::Result<ComponentDefs> {
    let defs: Vec<RawComponentDef> = serde_json::from_str(body)?;
    Ok(defs.into_iter().map(|d| (d.unique_name, (d.name, d.tradable))).collect())
}

/// Every Prime item's component quantities in one category file's JSON,
/// tagged with that file's [`EquipmentCategory`] (see [`category_for_file`]).
/// Non-tradable components (plain crafting resources like Orokin Cell) are
/// dropped — they're real Foundry ingredients but never a relic-sourced Prime
/// Part, so they don't belong in a relic-farming BOM.
fn parse_category(
    body: &str,
    category: EquipmentCategory,
    defs: &ComponentDefs,
) -> anyhow::Result<Vec<Entry>> {
    let items: Vec<RawItem> = serde_json::from_str(body)?;
    Ok(items
        .into_iter()
        .filter(|i| i.is_prime)
        .flat_map(|i| {
            i.components.into_iter().filter_map(move |c| {
                let (part, tradable) = match c.name {
                    Some(name) => (name, c.tradable),
                    None => defs.get(c.unique_name.as_deref()?).cloned()?,
                };
                tradable.then(|| Entry {
                    prime: i.name.clone(),
                    part,
                    quantity: c.item_count,
                    category,
                    unique_name: c.unique_name,
                    prime_path: i.unique_name.clone(),
                })
            })
        })
        .collect())
}

/// GET one `warframe-items` data file's body.
async fn get_file(client: &reqwest::Client, file: &str) -> anyhow::Result<String> {
    let url = format!("{BASE}/{file}.json");
    tracing::debug!("GET {url}");
    Ok(client.get(&url).send().await?.error_for_status()?.text().await?)
}

/// Fetch every Prime item's component quantities across the per-category
/// files that carry Prime items. A single category's fetch/parse failure is
/// logged and skipped rather than failing the whole load — partial quantity
/// data (shown only where known, see [`PartQuantities::get`]) beats none.
async fn fetch(client: &reqwest::Client) -> anyhow::Result<Vec<Entry>> {
    // Without the shared component definitions no category file can name its
    // parts, so this one is fatal rather than skipped.
    let defs = parse_component_defs(&get_file(client, "Components").await?)?;
    let mut entries = Vec::new();
    for category in CATEGORIES {
        let body = match get_file(client, category).await {
            Ok(body) => body,
            Err(e) => {
                tracing::warn!("part quantities: fetching {category} failed: {e}");
                continue;
            }
        };
        match parse_category(&body, category_for_file(category), &defs) {
            Ok(mut parsed) => entries.append(&mut parsed),
            Err(e) => tracing::warn!("part quantities: parsing {category} failed: {e}"),
        }
    }
    if entries.is_empty() {
        anyhow::bail!("no part quantity data fetched from any category");
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_category_keeps_only_prime_items_and_their_components() {
        let body = r#"[
            {
                "name": "Ash Prime",
                "isPrime": true,
                "components": [
                    {"name": "Blueprint", "itemCount": 1, "tradable": true},
                    {"name": "Chassis", "itemCount": 1, "tradable": true}
                ]
            },
            {
                "name": "Ash",
                "isPrime": false,
                "components": [{"name": "Blueprint", "itemCount": 1, "tradable": true}]
            }
        ]"#;
        let entries = parse_category(body, EquipmentCategory::Warframe, &ComponentDefs::new()).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.contains(&Entry {
            prime: "Ash Prime".to_string(),
            part: "Chassis".to_string(),
            quantity: 1,
            category: EquipmentCategory::Warframe,
            unique_name: None,
            prime_path: None,
        }));
        assert!(!entries.iter().any(|e| e.prime == "Ash"));
    }

    #[test]
    fn parse_category_captures_multi_quantity_parts() {
        let body = r#"[
            {
                "name": "Afuris Prime",
                "isPrime": true,
                "components": [
                    {"name": "Blueprint", "itemCount": 1, "tradable": true},
                    {"name": "Barrel", "itemCount": 2, "tradable": true},
                    {"name": "Receiver", "itemCount": 2, "tradable": true},
                    {"name": "Link", "itemCount": 1, "tradable": true}
                ]
            }
        ]"#;
        let entries = parse_category(body, EquipmentCategory::Primary, &ComponentDefs::new()).unwrap();
        let quantities = PartQuantities::new(entries);
        assert_eq!(
            quantities.get(&PrimePart { prime: "Afuris Prime".to_string(), part: "Barrel".to_string() }),
            Some(2)
        );
        assert_eq!(
            quantities.get(&PrimePart { prime: "Afuris Prime".to_string(), part: "Link".to_string() }),
            Some(1)
        );
    }

    #[test]
    fn parse_category_drops_non_tradable_resource_components() {
        // Real WFCD shape for Afentis Prime: Orokin Cell is a plain Foundry
        // ingredient (type: "Resource", tradable: false, empty drops), not a
        // relic-sourced Prime Part — it must not show up as a BOM gap.
        let body = r#"[
            {
                "name": "Afentis Prime",
                "isPrime": true,
                "components": [
                    {"name": "Blueprint", "itemCount": 1, "tradable": true},
                    {"name": "Barrel", "itemCount": 1, "tradable": true},
                    {"name": "Orokin Cell", "itemCount": 10, "tradable": false, "type": "Resource"}
                ]
            }
        ]"#;
        let entries = parse_category(body, EquipmentCategory::Primary, &ComponentDefs::new()).unwrap();
        assert!(!entries.iter().any(|e| e.part == "Orokin Cell"));
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn parse_category_resolves_components_through_components_json() {
        // WFCD's current shape: components carry only `uniqueName` +
        // `itemCount`; name/tradable live in `Components.json`, which has no
        // entry at all for plain resources like Orokin Cell.
        let defs = parse_component_defs(
            r#"[
                {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/AshPrimeBlueprint", "name": "Blueprint", "tradable": true},
                {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/AshPrimeChassisComponent", "name": "Chassis", "tradable": true}
            ]"#,
        )
        .unwrap();
        let body = r#"[
            {
                "name": "Ash Prime",
                "isPrime": true,
                "components": [
                    {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/AshPrimeBlueprint", "itemCount": 1},
                    {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/AshPrimeChassisComponent", "itemCount": 1},
                    {"uniqueName": "/Lotus/Types/Items/MiscItems/OrokinCell", "itemCount": 1}
                ]
            }
        ]"#;
        let entries = parse_category(body, EquipmentCategory::Warframe, &defs).unwrap();
        let mut parts: Vec<&str> = entries.iter().map(|e| e.part.as_str()).collect();
        parts.sort_unstable();
        assert_eq!(parts, vec!["Blueprint", "Chassis"]);
    }

    fn citrine_quantities() -> PartQuantities {
        let defs = parse_component_defs(
            r#"[
                {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeBlueprint", "name": "Blueprint", "tradable": true},
                {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeHelmetComponent", "name": "Neuroptics", "tradable": true},
                {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeSystemsComponent", "name": "Systems", "tradable": true},
                {"uniqueName": "/Lotus/Types/Recipes/Weapons/WeaponParts/PrimeBoHandle", "name": "Handle", "tradable": true}
            ]"#,
        )
        .unwrap();
        let frames = r#"[{"name": "Citrine Prime", "isPrime": true, "components": [
            {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeBlueprint", "itemCount": 1},
            {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeHelmetComponent", "itemCount": 1},
            {"uniqueName": "/Lotus/Types/Recipes/WarframeRecipes/CitrinePrimeSystemsComponent", "itemCount": 1}
        ]}]"#;
        let melee = r#"[{"name": "Bo Prime", "isPrime": true, "components": [
            {"uniqueName": "/Lotus/Types/Recipes/Weapons/WeaponParts/PrimeBoHandle", "itemCount": 1}
        ]}]"#;
        let mut entries = parse_category(frames, EquipmentCategory::Warframe, &defs).unwrap();
        entries.extend(parse_category(melee, EquipmentCategory::Melee, &defs).unwrap());
        PartQuantities::new(entries)
    }

    fn pp(prime: &str, part: &str) -> Option<PrimePart> {
        Some(PrimePart { prime: prime.to_string(), part: part.to_string() })
    }

    #[test]
    fn part_for_item_type_resolves_built_components_and_their_blueprints_exactly() {
        let q = citrine_quantities();
        let r = |t: &str| q.part_for_item_type(&format!("/Lotus/Types/Recipes/{t}"));
        // Built component (`MiscItems[]`) — WFCD's own uniqueName.
        assert_eq!(r("WarframeRecipes/CitrinePrimeSystemsComponent"), pp("Citrine Prime", "Systems"));
        // Unbuilt component blueprint (`Recipes[]`): DE swaps `Component` for
        // `Blueprint` (verified against DE's public ExportRecipes).
        assert_eq!(r("WarframeRecipes/CitrinePrimeSystemsBlueprint"), pp("Citrine Prime", "Systems"));
        // DE's `Helmet` comes back as WFCD's `Neuroptics` with no rename step.
        assert_eq!(r("WarframeRecipes/CitrinePrimeHelmetBlueprint"), pp("Citrine Prime", "Neuroptics"));
        // The main blueprint is itself the WFCD component uniqueName.
        assert_eq!(r("WarframeRecipes/CitrinePrimeBlueprint"), pp("Citrine Prime", "Blueprint"));
        // Weapon part blueprints append `Blueprint`; a `Prime`-first internal
        // name the camelCase heuristic can't decode still resolves.
        assert_eq!(r("Weapons/WeaponParts/PrimeBoHandle"), pp("Bo Prime", "Handle"));
        assert_eq!(r("Weapons/WeaponParts/PrimeBoHandleBlueprint"), pp("Bo Prime", "Handle"));
        // Unknown — never guessed.
        assert_eq!(r("WarframeRecipes/AshChassisBlueprint"), None);
    }

    #[test]
    fn parts_for_returns_every_component_for_a_known_prime_and_empty_for_unknown() {
        let quantities = PartQuantities::from_entries_for_test(vec![
            ("Afuris Prime".to_string(), "Barrel".to_string(), 2),
            ("Afuris Prime".to_string(), "Link".to_string(), 1),
            ("Loki Prime".to_string(), "Systems".to_string(), 1),
        ]);
        let mut afuris = quantities.parts_for("Afuris Prime");
        afuris.sort();
        assert_eq!(afuris, vec![("Barrel".to_string(), 2), ("Link".to_string(), 1)]);
        assert!(quantities.parts_for("Nonexistent Prime").is_empty());
    }

    #[test]
    fn primes_is_sorted_and_deduped() {
        let quantities = PartQuantities::from_entries_for_test(vec![
            ("Loki Prime".to_string(), "Systems".to_string(), 1),
            ("Afuris Prime".to_string(), "Barrel".to_string(), 2),
            ("Afuris Prime".to_string(), "Link".to_string(), 1),
        ]);
        assert_eq!(quantities.primes(), vec!["Afuris Prime", "Loki Prime"]);
    }

    #[test]
    fn has_prime_true_only_for_a_known_prime() {
        let quantities = PartQuantities::from_entries_for_test(vec![(
            "Afuris Prime".to_string(),
            "Barrel".to_string(),
            2,
        )]);
        assert!(quantities.has_prime("Afuris Prime"));
        assert!(!quantities.has_prime("Nonexistent Prime"));
    }

    #[test]
    fn get_is_none_for_an_unknown_part() {
        let quantities = PartQuantities::new(Vec::new());
        assert_eq!(
            quantities.get(&PrimePart { prime: "Nonexistent Prime".to_string(), part: "Blueprint".to_string() }),
            None
        );
    }

    #[test]
    fn parse_category_ignores_non_component_items_gracefully() {
        // Items without a `components` field (resources, mods, …) default to
        // empty rather than failing the whole file's parse.
        let body = r#"[{"name": "Loki Prime", "isPrime": true}]"#;
        let entries = parse_category(body, EquipmentCategory::Warframe, &ComponentDefs::new()).unwrap();
        assert!(entries.is_empty());
    }

    #[test]
    fn category_for_file_maps_archwing_and_companion_sources_to_one_bucket_each() {
        assert_eq!(category_for_file("Warframes"), EquipmentCategory::Warframe);
        assert_eq!(category_for_file("Archwing"), EquipmentCategory::Archwing);
        assert_eq!(category_for_file("Arch-Gun"), EquipmentCategory::Archwing);
        assert_eq!(category_for_file("Arch-Melee"), EquipmentCategory::Archwing);
        assert_eq!(category_for_file("Sentinels"), EquipmentCategory::Companion);
        assert_eq!(category_for_file("SentinelWeapons"), EquipmentCategory::Companion);
        assert_eq!(category_for_file("Pets"), EquipmentCategory::Companion);
        assert_eq!(category_for_file("Necramechs"), EquipmentCategory::Other);
    }

    #[test]
    fn category_for_returns_the_assigned_category_or_other_for_an_unknown_prime() {
        let quantities = PartQuantities::from_entries_with_category_for_test(vec![(
            "Carrier Prime".to_string(),
            "Blueprint".to_string(),
            1,
            EquipmentCategory::Companion,
        )]);
        assert_eq!(quantities.category_for("Carrier Prime"), EquipmentCategory::Companion);
        assert_eq!(quantities.category_for("Nonexistent Prime"), EquipmentCategory::Other);
    }

    /// The naming rules in [`crate::prime_part`] and [`Self::prime_at`]'s
    /// one-path-per-Prime assumption, checked against today's real catalogues.
    /// `cargo test -p wf-relic -- --ignored live_`
    #[tokio::test]
    #[ignore = "downloads the live WFCD catalogues"]
    async fn live_every_prime_reward_names_exactly_one_known_part() {
        let client = wf_data::http_client();
        let quantities = PartQuantities::new(fetch(&client).await.unwrap());
        let paths: std::collections::HashSet<&String> = quantities.prime_by_path.values().collect();
        assert_eq!(paths.len(), quantities.primes().len(), "every Prime has its own path");
        assert_eq!(paths.len(), quantities.prime_by_path.len(), "no Prime has two paths");

        let relics = crate::RelicIndex::load_cached(&client, Duration::ZERO).await.unwrap();
        let unknown: std::collections::BTreeSet<&str> = relics
            .all()
            .iter()
            .flat_map(|r| &r.rewards)
            .map(|r| r.item_name.as_str())
            .filter(|name| name.split_whitespace().any(|w| w == "Prime"))
            // A Kubrow collar, which WFCD doesn't list as a Prime.
            .filter(|name| !name.starts_with("Kavasa Prime"))
            .filter(|name| quantities.get(&crate::prime_part(name)).is_none())
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }
}

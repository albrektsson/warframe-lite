//! Names for the codes DE's world state uses for places and missions.

use std::collections::HashMap;
use std::io::Cursor;
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;

/// DE's Public Export: an index of its current files, and those files.
const INDEX_URL: &str = "https://origin.warframe.com/PublicExport/index_en.txt.lzma";
const MANIFEST_URL: &str = "https://content.warframe.com/PublicExport/Manifest";
const REGIONS_FILE: &str = "ExportRegions_en.json";

const CACHE_FILE: &str = "node-names-v1.json";
/// The export only changes with a game update.
const CACHE_TTL: Duration = Duration::from_secs(24 * 3600);

/// Star chart node names by code, e.g. `SolNode18` is "Rhea (Saturn)".
#[derive(Debug, Clone, Default)]
pub(crate) struct NodeNames(HashMap<String, String>);

impl NodeNames {
    pub(crate) async fn load(client: &reqwest::Client) -> anyhow::Result<Self> {
        let (names, _) = crate::cache::load_or_fetch(CACHE_FILE, CACHE_TTL, || download(client)).await?;
        Ok(Self(names))
    }

    /// The name of `node`, or its code if it has none.
    pub(crate) fn name<'a>(&'a self, node: &'a str) -> &'a str {
        self.0.get(node).map_or(node, String::as_str)
    }
}

async fn download(client: &reqwest::Client) -> anyhow::Result<HashMap<String, String>> {
    let get = |url: String| async move {
        let response = client.get(&url).header("User-Agent", crate::DE_USER_AGENT).send().await?;
        anyhow::Ok(response.error_for_status()?.bytes().await?)
    };
    let index = get(INDEX_URL.to_string()).await.context("fetching DE's export index")?;
    let file = regions_file(&index)?;
    let regions = get(format!("{MANIFEST_URL}/{file}")).await.context("fetching DE's region export")?;
    parse_regions(&regions)
}

/// The region export's current name (it ends in a hash) from the compressed
/// `index`.
fn regions_file(index: &[u8]) -> anyhow::Result<String> {
    let mut text = Vec::new();
    lzma_rs::lzma_decompress(&mut Cursor::new(index), &mut text).context("unpacking DE's export index")?;
    let text = String::from_utf8_lossy(&text);
    let file = text.lines().map(str::trim).find(|line| line.starts_with(REGIONS_FILE));
    file.map(str::to_string).with_context(|| format!("no {REGIONS_FILE} in DE's export index"))
}

fn parse_regions(json: &[u8]) -> anyhow::Result<HashMap<String, String>> {
    #[derive(Deserialize)]
    struct Export {
        #[serde(rename = "ExportRegions")]
        regions: Vec<Region>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Region {
        unique_name: String,
        name: String,
        system_name: String,
    }
    let export: Export = serde_json::from_slice(json).context("parsing DE's region export")?;
    let name = |r: Region| {
        // A few are all in capitals.
        let shouted = !r.name.contains(char::is_lowercase);
        let name = if shouted { title_case(&r.name.trim().replace(' ', "_")) } else { r.name.trim().to_string() };
        (r.unique_name, format!("{name} ({})", r.system_name.trim()))
    };
    Ok(export.regions.into_iter().map(name).collect())
}

/// A mission type's name. One not known here is spelled out from its code.
pub(crate) fn mission_type(code: &str) -> String {
    let known = MISSION_TYPES.iter().find(|(known, _)| *known == code);
    known.map_or_else(|| title_case(code.trim_start_matches("MT_")), |(_, name)| name.to_string())
}

/// `VOID_CASCADE` as "Void Cascade".
fn title_case(code: &str) -> String {
    let word = |word: &str| {
        let (first, rest) = word.split_at_checked(1).unwrap_or((word, ""));
        first.to_uppercase() + &rest.to_lowercase()
    };
    code.split('_').map(word).collect::<Vec<_>>().join(" ")
}

/// A relic tier's name, or its code if it's a new one.
pub(crate) fn tier(code: &str) -> &str {
    match code {
        "VoidT1" => "Lith",
        "VoidT2" => "Meso",
        "VoidT3" => "Neo",
        "VoidT4" => "Axi",
        "VoidT5" => "Requiem",
        "VoidT6" => "Omnia",
        other => other,
    }
}

/// A Railjack node's name and mission type.
pub(crate) fn railjack(node: &str) -> Option<(&'static str, &'static str)> {
    RAILJACK_NODES.iter().find(|(code, ..)| *code == node).map(|(_, name, mission)| (*name, *mission))
}

/// The mission types whose code doesn't already say what players call them.
/// Saved fissure filters hold these names, so don't respell them.
const MISSION_TYPES: &[(&str, &str)] = &[
    ("MT_ARENA", "Rathuum"),
    ("MT_ARTIFACT", "Disruption"),
    ("MT_CONVOY_DEFENSE", "Convoy"),
    ("MT_CORRUPTION", "Void Flood"),
    ("MT_ENDLESS_CAPTURE", "Legacyte Harvest"),
    ("MT_EVACUATION", "Defection"),
    ("MT_EXCAVATE", "Excavation"),
    ("MT_INTEL", "Spy"),
    ("MT_LANDSCAPE", "Free Roam"),
    ("MT_PURIFY", "Infested Salvage"),
    ("MT_RETRIEVAL", "Hijack"),
    ("MT_SECTOR", "Dark Sector"),
    ("MT_TERRITORY", "Interception"),
];

/// Railjack nodes, where Void Storms are. DE's export leaves these out, so
/// they're listed here (names from WFCD's `warframe-worldstate-data`).
const RAILJACK_NODES: &[(&str, &str, &str)] = &[
    ("CrewBattleNode501", "Mordo Cluster (Saturn)", "Skirmish"),
    ("CrewBattleNode502", "Sover Strait (Earth)", "Skirmish"),
    ("CrewBattleNode503", "Bifrost Echo (Venus)", "Extermination"),
    ("CrewBattleNode504", "Arva Vector (Neptune)", "Defense"),
    ("CrewBattleNode505", "Ruse War Field (Veil)", "Skirmish"),
    ("CrewBattleNode509", "Iota Temple (Earth)", "Skirmish"),
    ("CrewBattleNode510", "Gian Point (Veil)", "Skirmish"),
    ("CrewBattleNode511", "Beacon Shield Ring (Venus)", "Volatile"),
    ("CrewBattleNode512", "Orvin-Haarc (Venus)", "Spy"),
    ("CrewBattleNode513", "Vesper Strait (Venus)", "Orphix"),
    ("CrewBattleNode514", "Falling Glory (Venus)", "Defense"),
    ("CrewBattleNode515", "Luckless Expanse (Venus)", "Survival"),
    ("CrewBattleNode516", "Nu-gua Mines (Neptune)", "Extermination"),
    ("CrewBattleNode518", "Ogal Cluster (Earth)", "Skirmish"),
    ("CrewBattleNode519", "Korm's Belt (Earth)", "Skirmish"),
    ("CrewBattleNode521", "Enkidu Ice Drifts (Neptune)", "Survival"),
    ("CrewBattleNode522", "Bendar Cluster (Earth)", "Skirmish"),
    ("CrewBattleNode523", "Mammon's Prospect (Neptune)", "Orphix"),
    ("CrewBattleNode524", "Sovereign Grasp (Neptune)", "Volatile"),
    ("CrewBattleNode525", "Brom Cluster (Neptune)", "Spy"),
    ("CrewBattleNode526", "Khufu Envoy (Pluto)", "Orphix"),
    ("CrewBattleNode527", "Seven Sirens (Pluto)", "Extermination"),
    ("CrewBattleNode528", "Obol Crossing (Pluto)", "Defense"),
    ("CrewBattleNode529", "Profit Margin (Pluto)", "Volatile"),
    ("CrewBattleNode530", "Kasio's Rest (Saturn)", "Skirmish"),
    ("CrewBattleNode531", "Fenton's Field (Pluto)", "Survival"),
    ("CrewBattleNode533", "Nodo Gap (Saturn)", "Skirmish"),
    ("CrewBattleNode534", "Lupal Pass (Saturn)", "Skirmish"),
    ("CrewBattleNode535", "Vand Cluster (Saturn)", "Skirmish"),
    ("CrewBattleNode536", "Peregrine Axis (Pluto)", "Spy"),
    ("CrewBattleNode538", "Calabash (Veil)", "Extermination"),
    ("CrewBattleNode539", "Numina (Veil)", "Volatile"),
    ("CrewBattleNode540", "Arc Silver (Veil)", "Defense"),
    ("CrewBattleNode541", "Erato (Veil)", "Orphix"),
    ("CrewBattleNode542", "Lu-yan (Veil)", "Survival"),
    ("CrewBattleNode543", "Sambir Cloud (Veil)", "Spy"),
    ("CrewBattleNode550", "Nsu Grid (Veil)", "Skirmish"),
    ("CrewBattleNode551", "Ganalen's Grave (Veil)", "Skirmish"),
    ("CrewBattleNode552", "Rya (Veil)", "Skirmish"),
    ("CrewBattleNode553", "Flexa (Veil)", "Skirmish"),
    ("CrewBattleNode554", "H-2 Cloud (Veil)", "Skirmish"),
    ("CrewBattleNode555", "R-9 Cloud (Veil)", "Skirmish"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_region_export_in_the_index() {
        let mut index = Vec::new();
        let text = "ExportRecipes_en.json!00_abc\r\nExportRegions_en.json!00_2LMkf4\r\nExportManifest.json!00_x";
        lzma_rs::lzma_compress(&mut Cursor::new(text), &mut index).unwrap();
        assert_eq!(regions_file(&index).unwrap(), "ExportRegions_en.json!00_2LMkf4");
        assert!(regions_file(b"<html>down</html>").is_err());
    }

    #[test]
    fn names_nodes_from_the_export() {
        let json = br#"{"ExportRegions":[
            {"uniqueName":"SolNode18","name":"Rhea","systemIndex":5,"systemName":"Saturn","missionIndex":13},
            {"uniqueName":"TauNode104","name":"VOID CASCADE","systemName":"Fornax"},
            {"uniqueName":"TauNode155","name":"Coral ","systemName":"Perita"}]}"#;
        let names = NodeNames(parse_regions(json).unwrap());
        assert_eq!(names.name("SolNode18"), "Rhea (Saturn)");
        assert_eq!(names.name("TauNode104"), "Void Cascade (Fornax)");
        assert_eq!(names.name("TauNode155"), "Coral (Perita)");
        assert_eq!(names.name("SolNode999"), "SolNode999");
    }

    #[test]
    fn names_missions_and_tiers() {
        assert_eq!(mission_type("MT_INTEL"), "Spy");
        assert_eq!(mission_type("MT_EXTERMINATION"), "Extermination");
        assert_eq!(mission_type("MT_MOBILE_DEFENSE"), "Mobile Defense");
        assert_eq!(mission_type("MT_BRAND_NEW"), "Brand New");
        assert_eq!(tier("VoidT4"), "Axi");
        assert_eq!(tier("VoidT9"), "VoidT9");
        assert_eq!(railjack("CrewBattleNode535"), Some(("Vand Cluster (Saturn)", "Skirmish")));
        assert_eq!(railjack("SolNode18"), None);
    }
}

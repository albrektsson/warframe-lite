//! PC Riven trade medians and relative popularity from WarframeStat.
//! One weekly request covers all weapons and both reroll states.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::riven_catalogue::RivenModCategory;

const URL: &str = "https://api.warframestat.us/pc/rivens";
const CACHE_FILE: &str = "riven-bulk-stats-v1.json";

/// The top-level category keys this endpoint uses, e.g. `"Rifle Riven Mod"`
/// — confirmed live to be exactly these seven, 1:1 with [`RivenModCategory`].
fn parse_category(key: &str) -> Option<RivenModCategory> {
    match key {
        "Rifle Riven Mod" => Some(RivenModCategory::Rifle),
        "Shotgun Riven Mod" => Some(RivenModCategory::Shotgun),
        "Pistol Riven Mod" => Some(RivenModCategory::Pistol),
        "Melee Riven Mod" => Some(RivenModCategory::Melee),
        "Archgun Riven Mod" => Some(RivenModCategory::Archgun),
        "Kitgun Riven Mod" => Some(RivenModCategory::Kitgun),
        "Zaw Riven Mod" => Some(RivenModCategory::Zaw),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct BulkRivenStat {
    median: f64,
    pop: u32,
}

/// `(category, weapon name, rerolled) -> stat`, kept as a flat `Vec` for the
/// cached shape (mirrors [`crate::riven_catalogue::RivenBaseValues`]) since
/// `serde_json` can't key a map on a tuple; collected into a `HashMap` by
/// [`RivenBulkStats::new`] for lookup.
type BulkStatsEntries = Vec<(RivenModCategory, String, bool, BulkRivenStat)>;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BulkStatsData {
    entries: BulkStatsEntries,
}

/// Bulk historical Riven price stats, keyed by `(mod category, weapon name,
/// rerolled)`. See the module doc for what this is and isn't.
pub struct RivenBulkStats {
    entries: HashMap<(RivenModCategory, String, bool), BulkRivenStat>,
}

impl RivenBulkStats {
    pub fn local() -> Option<(Self, bool)> {
        wf_data::cache::load_blob(CACHE_FILE).map(|entry| {
            let current = entry.age() < crate::CATALOGUE_TTL;
            (Self::new(entry.value), current)
        })
    }

    fn new(data: BulkStatsData) -> Self {
        Self {
            entries: data.entries.into_iter().map(|(cat, name, rerolled, stat)| ((cat, name, rerolled), stat)).collect(),
        }
    }

    /// An empty stats set — every lookup returns `None`. For tests and a
    /// failed-fetch-with-no-cache fallback.
    pub fn empty() -> Self {
        Self { entries: HashMap::new() }
    }

    /// Synthetic medians with a fixed relative popularity for tests.
    pub fn from_entries_for_test(entries: Vec<(RivenModCategory, String, bool, u32)>) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|(cat, name, rerolled, median)| {
                    ((cat, name, rerolled), BulkRivenStat { median: median as f64, pop: 1 })
                })
                .collect(),
        }
    }

    /// Relative popularity is not a sample count. Keep all matched medians.
    pub fn median_plat(&self, mod_category: RivenModCategory, weapon_name: &str, rerolled: bool) -> Option<u32> {
        let stat = self.entries.get(&(mod_category, weapon_name.to_string(), rerolled))?;
        Some(stat.median.round() as u32)
    }

    pub fn popularity(&self, category: RivenModCategory, name: &str, rerolled: bool) -> Option<u32> {
        self.entries.get(&(category, name.to_string(), rerolled)).map(|s| s.pop)
    }

    /// Fetch + cache (weekly TTL, stale-served on failure), mirroring
    /// [`crate::riven_catalogue::RivenCatalogue::load_cached`].
    pub async fn load_cached(client: &reqwest::Client) -> anyhow::Result<Self> {
        Ok(Self::load_cached_with_origin(client).await?.0)
    }

    /// [`Self::load_cached`], also reporting whether the data came from the
    /// local cache or a download (see [`wf_data::cache::load_or_fetch`]).
    pub async fn load_cached_with_origin(client: &reqwest::Client) -> anyhow::Result<(Self, wf_data::cache::Origin)> {
        let (data, origin) = wf_data::cache::load_or_fetch::<BulkStatsData, _>(CACHE_FILE, crate::CATALOGUE_TTL, || fetch(client)).await?;
        tracing::info!("riven bulk stats: {}", origin.describe());
        Ok((Self::new(data), origin))
    }
}

#[derive(Debug, Deserialize)]
struct RawStat {
    median: f64,
    pop: u32,
}

#[derive(Debug, Deserialize, Default)]
struct RawWeaponEntry {
    #[serde(default)]
    unrolled: Option<RawStat>,
    #[serde(default)]
    rerolled: Option<RawStat>,
}

fn parse_body(body: &str) -> anyhow::Result<BulkStatsEntries> {
    let raw: HashMap<String, HashMap<String, RawWeaponEntry>> = serde_json::from_str(body)?;
    let mut entries = Vec::new();
    for (category_key, weapons) in raw {
        let Some(mod_category) = parse_category(&category_key) else {
            continue;
        };
        for (weapon_name, entry) in weapons {
            if let Some(s) = entry.unrolled {
                entries.push((mod_category, weapon_name.clone(), false, BulkRivenStat { median: s.median, pop: s.pop }));
            }
            if let Some(s) = entry.rerolled {
                entries.push((mod_category, weapon_name.clone(), true, BulkRivenStat { median: s.median, pop: s.pop }));
            }
        }
    }
    Ok(entries)
}

async fn fetch(client: &reqwest::Client) -> anyhow::Result<BulkStatsData> {
    tracing::debug!("GET {URL}");
    let body = client.get(URL).send().await?.error_for_status()?.text().await?;
    let entries = parse_body(&body)?;
    if entries.is_empty() {
        anyhow::bail!("no riven bulk stats parsed");
    }
    Ok(BulkStatsData { entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_sample_body_into_both_rerolled_and_unrolled_entries() {
        let body = r#"{
            "Rifle Riven Mod": {
                "Soma Prime": {
                    "unrolled": {"itemType": "Rifle Riven Mod", "compatibility": "Soma Prime",
                                 "rerolled": false, "avg": 30, "stddev": 5, "min": 20, "max": 40,
                                 "pop": 6, "median": 28},
                    "rerolled": {"itemType": "Rifle Riven Mod", "compatibility": "Soma Prime",
                                 "rerolled": true, "avg": 90, "stddev": 20, "min": 50, "max": 200,
                                 "pop": 10, "median": 80}
                }
            },
            "Unknown Category": {
                "Something": {"unrolled": {"median": 9, "pop": 1}}
            }
        }"#;
        let entries = parse_body(body).unwrap();
        assert_eq!(entries.len(), 2);
        let stats = RivenBulkStats::new(BulkStatsData { entries });
        assert_eq!(stats.median_plat(RivenModCategory::Rifle, "Soma Prime", false), Some(28));
        assert_eq!(stats.median_plat(RivenModCategory::Rifle, "Soma Prime", true), Some(80));
    }

    #[test]
    fn low_popularity_preserves_the_median() {
        let stats = RivenBulkStats::new(BulkStatsData {
            entries: vec![(RivenModCategory::Melee, "Test Melee".to_string(), false, BulkRivenStat { median: 500.0, pop: 1 })],
        });
        assert_eq!(stats.median_plat(RivenModCategory::Melee, "Test Melee", false), Some(500));
    }

    #[test]
    fn an_unmatched_weapon_or_state_returns_none() {
        let stats = RivenBulkStats::new(BulkStatsData {
            entries: vec![(RivenModCategory::Melee, "Test Melee".to_string(), false, BulkRivenStat { median: 50.0, pop: 10 })],
        });
        assert_eq!(stats.median_plat(RivenModCategory::Melee, "Unknown Weapon", false), None);
        assert_eq!(stats.median_plat(RivenModCategory::Melee, "Test Melee", true), None);
    }

    #[test]
    fn empty_stats_returns_none_for_every_lookup() {
        let stats = RivenBulkStats::empty();
        assert_eq!(stats.median_plat(RivenModCategory::Rifle, "Anything", false), None);
    }
}

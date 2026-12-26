//! Live Void Fissures, from the world state DE publishes for the game itself.
//!
//! General world state (Void Trader, open-world cycles) is out of scope — see
//! ADR-0007. This module keeps only the Fissure feed, which is a relic feature:
//! the mastery plan uses the active-fissure tiers to flag which owned relics are
//! crackable right now.
//!
//! We deserialize only the subset of fields warframe-lite currently uses;
//! serde ignores the (very large) remainder of the payload. It has codes where
//! players know names; [`crate::nodes`] translates them.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::nodes::{self, NodeNames};

/// One feed for every platform.
const URL: &str = "https://api.warframe.com/cdn/worldState.php";

/// A single active Void Fissure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fissure {
    /// Human-readable node, e.g. "Hepit (Void)".
    pub node: String,
    /// Mission type, e.g. "Capture".
    pub mission_type: String,
    /// Relic tier, e.g. "Lith", "Meso", "Neo", "Axi", "Requiem".
    pub tier: String,
    /// Whether this is a Steel Path fissure.
    pub is_hard: bool,
    /// Whether this is a Void Storm (Railjack) fissure.
    pub is_storm: bool,
    /// RFC3339 expiry timestamp.
    pub expiry: String,
}

impl Fissure {
    /// Time remaining until expiry, pre-formatted (e.g. "42m 10s").
    pub fn eta(&self) -> String {
        format_eta(&self.expiry)
    }

    /// Whole minutes until expiry, 0 once it has passed or if it's unknown.
    pub fn minutes_left(&self) -> i64 {
        parse_ts(&self.expiry).map_or(0, |expiry| (expiry - OffsetDateTime::now_utc()).whole_minutes().max(0))
    }

    /// Whether the fissure has not yet expired.
    pub fn active(&self) -> bool {
        !is_expired(&self.expiry)
    }
}

/// A fissure-panel filter: OR within each field, AND across fields. An empty
/// set on any field means "no filter on that field" (matches the convention
/// wf-browse's `tier_matches()` already uses for relic filters).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FissureFilter {
    pub tiers: std::collections::HashSet<String>,
    pub mission_types: std::collections::HashSet<String>,
    /// "Normal" | "SteelPath" | "VoidStorm" — no spaces, so these tokens
    /// round-trip safely through the control-socket wire format unchanged.
    pub kinds: std::collections::HashSet<String>,
}

impl FissureFilter {
    /// Whether any field constrains the filter at all.
    pub fn is_active(&self) -> bool {
        !self.tiers.is_empty() || !self.mission_types.is_empty() || !self.kinds.is_empty()
    }

    pub fn matches(&self, f: &Fissure) -> bool {
        let kind = if f.is_storm {
            "VoidStorm"
        } else if f.is_hard {
            "SteelPath"
        } else {
            "Normal"
        };
        (self.tiers.is_empty() || self.tiers.contains(&f.tier))
            && (self.mission_types.is_empty() || self.mission_types.contains(&f.mission_type))
            && (self.kinds.is_empty() || self.kinds.contains(kind))
    }
}

/// The slice of world-state warframe-lite consumes: just the live Fissures
/// (see ADR-0007 — general world state is out of scope).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldState {
    pub fissures: Vec<Fissure>,
}

impl WorldState {
    /// The relic tiers (e.g. "Axi", "Requiem") with at least one currently
    /// active Fissure — used to flag which owned relics are crackable right
    /// now.
    pub fn active_fissure_tiers(&self) -> std::collections::HashSet<String> {
        self.fissures.iter().filter(|f| f.active()).map(|f| f.tier.clone()).collect()
    }
}

/// Fetch the current world-state.
pub async fn fetch(client: &reqwest::Client) -> anyhow::Result<WorldState> {
    tracing::debug!("GET {URL}");
    let response = client.get(URL).header("User-Agent", crate::DE_USER_AGENT).send().await?;
    let json = response.error_for_status()?.bytes().await?;
    // Fissures are worth showing even if we can't say where they are.
    let names = NodeNames::load(client).await.unwrap_or_else(|e| {
        tracing::warn!("no names for fissure locations: {e:#}");
        NodeNames::default()
    });
    parse(&json, &names, OffsetDateTime::now_utc())
}

/// The fissures in DE's world state that are open at `now`.
fn parse(json: &[u8], names: &NodeNames, now: OffsetDateTime) -> anyhow::Result<WorldState> {
    let feed: Feed = serde_json::from_slice(json).context("parsing DE's world state")?;
    let missions = feed.active_missions.into_iter().filter(|m| m.open.contains(now)).map(|m| Fissure {
        node: names.name(&m.node).to_string(),
        mission_type: nodes::mission_type(&m.mission_type),
        tier: nodes::tier(&m.modifier).to_string(),
        is_hard: m.hard,
        is_storm: false,
        expiry: m.open.expiry(),
    });
    let storms = feed.void_storms.into_iter().filter(|s| s.open.contains(now)).map(|s| {
        let (node, mission_type) = nodes::railjack(&s.node).unwrap_or((&s.node, "Railjack"));
        Fissure {
            node: node.to_string(),
            mission_type: mission_type.to_string(),
            tier: nodes::tier(&s.active_mission_tier).to_string(),
            is_hard: false,
            is_storm: true,
            expiry: s.open.expiry(),
        }
    });
    Ok(WorldState { fissures: missions.chain(storms).collect() })
}

/// The part of DE's world state we read. `active_missions` must be there: if DE
/// ever renames it, that's an error, not a world without fissures.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Feed {
    active_missions: Vec<ActiveMission>,
    #[serde(default)]
    void_storms: Vec<VoidStorm>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ActiveMission {
    node: String,
    mission_type: String,
    /// The relic tier.
    modifier: String,
    /// Steel Path. Left out otherwise.
    #[serde(default)]
    hard: bool,
    #[serde(flatten)]
    open: Open,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VoidStorm {
    node: String,
    active_mission_tier: String,
    #[serde(flatten)]
    open: Open,
}

/// When a fissure is open. The next ones are listed before they start.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Open {
    #[serde(deserialize_with = "mongo_date")]
    activation: OffsetDateTime,
    #[serde(deserialize_with = "mongo_date")]
    expiry: OffsetDateTime,
}

impl Open {
    fn contains(&self, now: OffsetDateTime) -> bool {
        self.activation <= now && now < self.expiry
    }

    fn expiry(&self) -> String {
        self.expiry.format(&time::format_description::well_known::Rfc3339).unwrap_or_default()
    }
}

/// `{"$date":{"$numberLong":"<milliseconds since 1970>"}}`
fn mongo_date<'de, D: serde::Deserializer<'de>>(date: D) -> Result<OffsetDateTime, D::Error> {
    #[derive(Deserialize)]
    struct Date {
        #[serde(rename = "$date")]
        date: Long,
    }
    #[derive(Deserialize)]
    struct Long {
        #[serde(rename = "$numberLong")]
        millis: String,
    }
    let millis: i64 = Date::deserialize(date)?.date.millis.parse().map_err(serde::de::Error::custom)?;
    OffsetDateTime::from_unix_timestamp(millis / 1000).map_err(serde::de::Error::custom)
}

/// Parse an RFC3339 timestamp, returning `None` on failure or empty input.
fn parse_ts(ts: &str) -> Option<OffsetDateTime> {
    if ts.is_empty() {
        return None;
    }
    OffsetDateTime::parse(ts, &time::format_description::well_known::Rfc3339).ok()
}

fn is_expired(ts: &str) -> bool {
    match parse_ts(ts) {
        Some(t) => t <= OffsetDateTime::now_utc(),
        None => false,
    }
}

/// Format the time remaining until `ts` as e.g. "1h 4m", "42m 10s", or "now".
fn format_eta(ts: &str) -> String {
    let Some(target) = parse_ts(ts) else {
        return String::new();
    };
    let remaining = target - OffsetDateTime::now_utc();
    format_duration(remaining)
}

/// Human-friendly duration formatting, showing the two most significant units.
fn format_duration(d: time::Duration) -> String {
    let secs = d.whole_seconds();
    if secs <= 0 {
        return "now".to_string();
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let s = secs % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m {s}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(time::Duration::seconds(0)), "now");
        assert_eq!(format_duration(time::Duration::seconds(-5)), "now");
        assert_eq!(format_duration(time::Duration::seconds(42)), "42s");
        assert_eq!(format_duration(time::Duration::seconds(130)), "2m 10s");
        assert_eq!(format_duration(time::Duration::seconds(3700)), "1h 1m");
        assert_eq!(format_duration(time::Duration::seconds(90_000)), "1d 1h");
    }

    #[test]
    fn empty_timestamp_is_not_expired_and_has_blank_eta() {
        assert!(!is_expired(""));
        assert_eq!(format_eta(""), "");
    }

    /// Shaped like the live feed on 2026-12-25.
    #[test]
    fn reads_the_open_fissures_from_the_feed() {
        let open = |from: u32, to: u32| {
            format!(
                r#""Activation":{{"$date":{{"$numberLong":"{from}000"}}}},"Expiry":{{"$date":{{"$numberLong":"{to}000"}}}}"#
            )
        };
        let (now_open, over, later) = (open(1000, 3000), open(1000, 2000), open(2500, 3000));
        let mission = |node: &str, more: &str, open: &str| {
            format!(r#"{{"_id":{{"$oid":"x"}},"Region":6,"Seed":1,{open},"Node":"{node}","MissionType":"MT_TERRITORY","Modifier":"VoidT2"{more}}}"#)
        };
        let json = format!(
            r#"{{"WorldSeed":"x","ActiveMissions":[{},{},{},{}],"VoidStorms":[{{"_id":{{"$oid":"x"}},"Node":"CrewBattleNode535",{now_open},"ActiveMissionTier":"VoidT4"}}]}}"#,
            mission("SolNode18", r#","Hard":true"#, &now_open),
            mission("SolNode25", "", &now_open),
            mission("SolNode25", "", &over),
            mission("SolNode25", "", &later),
        );
        let now = OffsetDateTime::from_unix_timestamp(2000).unwrap();
        let world = parse(json.as_bytes(), &NodeNames::default(), now).unwrap();
        let expected = |node: &str, mission_type: &str, tier: &str, is_hard, is_storm| Fissure {
            node: node.into(),
            mission_type: mission_type.into(),
            tier: tier.into(),
            is_hard,
            is_storm,
            expiry: "1970-01-01T00:50:00Z".into(),
        };
        assert_eq!(
            world.fissures,
            [
                expected("SolNode18", "Interception", "Meso", true, false),
                expected("SolNode25", "Interception", "Meso", false, false),
                expected("Vand Cluster (Saturn)", "Skirmish", "Axi", false, true),
            ]
        );
    }

    #[test]
    fn a_feed_without_fissure_data_is_an_error() {
        let now = OffsetDateTime::UNIX_EPOCH;
        assert!(parse(br#"{"WorldSeed":"x"}"#, &NodeNames::default(), now).is_err());
        assert!(parse(br#"{"ActiveMissions":[]}"#, &NodeNames::default(), now).unwrap().fissures.is_empty());
    }

    fn fissure(tier: &str, mission_type: &str, is_hard: bool, is_storm: bool) -> Fissure {
        Fissure {
            node: "Hepit (Void)".to_string(),
            mission_type: mission_type.to_string(),
            tier: tier.to_string(),
            is_hard,
            is_storm,
            expiry: String::new(),
        }
    }

    #[test]
    fn empty_filter_matches_everything() {
        let filter = FissureFilter::default();
        assert!(!filter.is_active());
        assert!(filter.matches(&fissure("Axi", "Capture", false, false)));
        assert!(filter.matches(&fissure("Lith", "Survival", true, false)));
    }

    #[test]
    fn tier_only_filter() {
        let filter = FissureFilter {
            tiers: ["Axi".to_string()].into_iter().collect(),
            ..Default::default()
        };
        assert!(filter.is_active());
        assert!(filter.matches(&fissure("Axi", "Capture", false, false)));
        assert!(!filter.matches(&fissure("Neo", "Capture", false, false)));
    }

    #[test]
    fn mission_type_only_filter() {
        let filter = FissureFilter {
            mission_types: ["Capture".to_string()].into_iter().collect(),
            ..Default::default()
        };
        assert!(filter.matches(&fissure("Axi", "Capture", false, false)));
        assert!(!filter.matches(&fissure("Axi", "Survival", false, false)));
    }

    #[test]
    fn kind_only_filter() {
        let steel_path = FissureFilter {
            kinds: ["SteelPath".to_string()].into_iter().collect(),
            ..Default::default()
        };
        assert!(steel_path.matches(&fissure("Axi", "Capture", true, false)));
        assert!(!steel_path.matches(&fissure("Axi", "Capture", false, false)));
        assert!(!steel_path.matches(&fissure("Axi", "Capture", false, true)));

        let normal = FissureFilter {
            kinds: ["Normal".to_string()].into_iter().collect(),
            ..Default::default()
        };
        assert!(normal.matches(&fissure("Axi", "Capture", false, false)));
        assert!(!normal.matches(&fissure("Axi", "Capture", true, false)));

        let void_storm = FissureFilter {
            kinds: ["VoidStorm".to_string()].into_iter().collect(),
            ..Default::default()
        };
        assert!(void_storm.matches(&fissure("Axi", "Capture", false, true)));
        assert!(!void_storm.matches(&fissure("Axi", "Capture", false, false)));
    }

    #[test]
    fn combined_filter_ors_within_field_and_ands_across_fields() {
        let filter = FissureFilter {
            tiers: ["Axi".to_string(), "Neo".to_string()].into_iter().collect(),
            mission_types: ["Capture".to_string()].into_iter().collect(),
            kinds: std::collections::HashSet::new(),
        };
        assert!(filter.matches(&fissure("Axi", "Capture", false, false)));
        assert!(filter.matches(&fissure("Neo", "Capture", false, false)));
        assert!(!filter.matches(&fissure("Axi", "Survival", false, false)));
        assert!(!filter.matches(&fissure("Lith", "Capture", false, false)));
    }
}

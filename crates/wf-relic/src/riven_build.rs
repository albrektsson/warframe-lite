//! Build preferences, optional community grades and Kuva planning.
use crate::{
    riven_advisor::{Action, Profile},
    DecodedRiven, RivenModCategory,
};
use std::collections::BTreeMap;

pub fn parse_tiers(input: &str) -> Result<BTreeMap<String, String>, String> {
    let mut tiers = BTreeMap::new();
    for (i, line) in input.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let error = || format!("Line {} needs a weapon and tier S, A, B, C, D or F.", i + 1);
        let (weapon, tier) = line.split_once([',', '\t']).ok_or_else(error)?;
        let name = weapon.trim().trim_matches('"').trim().to_lowercase();
        let tier = tier.trim().trim_matches('"').to_ascii_uppercase();
        if name == "weapon" && tier == "TIER" {
            continue;
        }
        if name.is_empty() || !matches!(tier.as_str(), "S" | "A" | "B" | "C" | "D" | "F") {
            return Err(error());
        }
        if tiers.insert(name.clone(), tier).is_some() {
            return Err(format!("Duplicate weapon on line {} ({name}).", i + 1));
        }
    }
    if tiers.is_empty() {
        return Err("Paste at least one weapon and tier.".into());
    }
    Ok(tiers)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    Critical,
    Status,
    Hybrid,
    Combo,
    Heavy,
    Attrition,
}
impl Build {
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::Status => "Status",
            Self::Hybrid => "Hybrid",
            Self::Combo => "Melee combo",
            Self::Heavy => "Heavy attack",
            Self::Attrition => "Non-critical Attrition",
        }
    }
    pub fn options(r: &DecodedRiven) -> &'static [Self] {
        use Build::*;
        match r.mod_category {
            RivenModCategory::Melee | RivenModCategory::Zaw => &[Combo, Heavy, Status],
            _ if matches!(r.weapon_name.as_str(), "Laetum" | "Phenmor" | "Felarx") => {
                &[Critical, Status, Hybrid, Attrition]
            }
            _ => &[Critical, Status, Hybrid],
        }
    }
    pub fn select(r: &DecodedRiven, p: &Profile, selected: Option<&String>) -> Self {
        let options = Self::options(r);
        if let Some(&b) = options
            .iter()
            .find(|b| selected.is_some_and(|v| v == b.label()))
        {
            return b;
        }
        if options.contains(&Self::Heavy) {
            return if matches!(
                r.weapon_name.as_str(),
                "Glaive" | "Cerata" | "Stropha" | "Redeemer" | "Corufell"
            ) {
                Self::Heavy
            } else {
                Self::Combo
            };
        }
        if p.crit < 16. && p.status >= 20. {
            Self::Status
        } else if p.crit >= 20. && p.status < 20. {
            Self::Critical
        } else {
            Self::Hybrid
        }
    }
    pub fn targets(self, r: &DecodedRiven) -> &'static str {
        match self {
            Self::Combo => "Range + Attack Speed + Critical Damage",
            Self::Heavy => "Initial Combo + Critical Damage + Melee Damage",
            Self::Status if Self::options(r).contains(&Self::Combo) => {
                "Range + Attack Speed + Status Chance"
            }
            Self::Status => "Multishot + Status Chance + Fire Rate",
            Self::Attrition => "Multishot + Damage + Fire Rate",
            Self::Hybrid
                if matches!(
                    r.weapon_name.as_str(),
                    "Gaze" | "Vermisplicer" | "Torid" | "Amprex"
                ) =>
            {
                "Multishot + Critical Damage + Fire Rate"
            }
            _ => "Multishot + Critical Damage + Critical Chance",
        }
    }
    pub fn negative(self, r: &DecodedRiven) -> &'static str {
        if self == Self::Attrition {
            "Reduced critical chance with a non-crit evolution"
        } else if Self::options(r).contains(&Self::Combo) {
            "Reduced finisher damage if finishers are unused"
        } else {
            "Reduced zoom if comfortable"
        }
    }
    pub(crate) fn weight(self, tag: &str, base: f64, r: &DecodedRiven, p: &Profile) -> f64 {
        use Build::*;
        if let Some(h) = &p.handling {
            let normal = !p.mode.starts_with("Incarnon");
            match tag {
                "WeaponFireRateMod" if h.trigger == "Held" || p.mode.contains("Charged Shot") => {
                    return 92.
                }
                "WeaponClipMaxMod" if normal && h.single_shot => return 10.,
                "WeaponReloadSpeedMod" if normal && h.slow_reload => return 72.,
                "WeaponProjectileSpeedMod"
                    if !h.projectile && r.mod_category != RivenModCategory::Shotgun =>
                {
                    return 15.
                }
                _ => {}
            }
        }
        match (self, tag) {
            (Attrition, "WeaponCritChanceMod" | "WeaponCritDamageMod") => 5.,
            (Attrition, "WeaponFireRateMod" | "WeaponDamageAmountMod") => 95.,
            (Status, "WeaponStunChanceMod") => 95.,
            (Status, "WeaponCritDamageMod" | "WeaponCritChanceMod") => base * 0.65,
            (Critical, "WeaponStunChanceMod") => base * 0.7,
            (Combo, "WeaponFireRateMod" | "ComboDurationMod") => 92.,
            (Combo, "WeaponMeleeComboInitialBonusMod") => 30.,
            (Heavy, "WeaponMeleeComboInitialBonusMod" | "WeaponDamageAmountMod") => 98.,
            (Heavy, "ComboDurationMod" | "WeaponMeleeComboBonusOnHitMod") => 15.,
            (Heavy, "WeaponMeleeRangeIncMod")
                if matches!(r.weapon_name.as_str(), "Glaive" | "Cerata") =>
            {
                25.
            }
            (_, "WeaponFireRateMod")
                if matches!(
                    r.weapon_name.as_str(),
                    "Gaze" | "Vermisplicer" | "Amprex" | "Phantasma"
                ) || (r.weapon_name == "Torid" && p.mode.starts_with("Incarnon")) =>
            {
                92.
            }
            (_, "WeaponClipMaxMod" | "WeaponAmmoMaxMod") if p.mode.starts_with("Incarnon") => 12.,
            (_, "WeaponProjectileSpeedMod")
                if matches!(r.weapon_name.as_str(), "Catchmoon" | "Arca Plasmor") =>
            {
                78.
            }
            _ => base,
        }
    }
}
pub fn tier_score(tier: &str) -> Option<u8> {
    match tier {
        "S" => Some(100),
        "A" => Some(85),
        "B" => Some(65),
        "C" => Some(45),
        "D" => Some(25),
        "F" => Some(0),
        _ => None,
    }
}
pub(crate) fn priority(
    action: Action,
    roll: Option<u8>,
    potential: Option<u8>,
    tier: Option<u8>,
) -> Option<u8> {
    if action != Action::Reroll {
        return None;
    }
    let p = potential?;
    let demand = tier.map_or(p, |t| p.midpoint(t));
    Some((100 - roll?).midpoint(demand))
}

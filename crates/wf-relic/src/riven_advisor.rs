//! Per-copy recommendations. See docs/specs/riven-advisor.md.
use crate::riven_build::{priority, tier_score, Build};
use crate::{
    riven_pricing::MIN_LISTINGS, DecodedRiven, DecodedStat, RivenBulkStats, RivenCatalogue,
    RivenListings,
};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};
use wf_data::{config::RivenSettings, riven_market::RivenAuction};

#[derive(Debug, Deserialize)]
pub struct Handling {
    pub trigger: String,
    pub projectile: bool,
    pub single_shot: bool,
    pub slow_reload: bool,
}
#[derive(Debug, Deserialize)]
pub struct Profile {
    pub name: String,
    pub mode: String,
    pub crit: f64,
    pub multiplier: f64,
    pub status: f64,
    pub usage: Option<f64>,
    #[serde(default)]
    pub handling: Option<Handling>,
}
impl Profile {
    pub fn title(&self) -> String {
        format!("{} · {}", self.name, self.mode)
    }
    fn critical(&self) -> f64 {
        (self.crit * (self.multiplier - 1.) / 40.).clamp(0., 1.)
    }
    pub fn potential(&self) -> u8 {
        let c = self.critical();
        let s = (self.status / 40.).clamp(0., 1.);
        (65. * c.max(s) + 35. * c.min(s)).round() as u8
    }
}
pub fn profiles(name: &str) -> &'static [Profile] {
    static DATA: LazyLock<HashMap<String, Vec<Profile>>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../data/weapon_profiles.json"))
            .expect("bundled weapon profiles")
    });
    DATA.get(&name.to_lowercase())
        .or_else(|| {
            DATA.values()
                .find(|v| v.iter().any(|p| p.name.eq_ignore_ascii_case(name)))
        })
        .map_or(&[], Vec::as_slice)
}
pub fn grade(score: Option<u8>) -> &'static str {
    match score {
        Some(90..) => "S",
        Some(75..) => "A",
        Some(60..) => "B",
        Some(40..) => "C",
        Some(_) => "D",
        None => "?",
    }
}

// Positions are persisted as identifiers in the price cache. Append only.
const STATS: &[(&str, &str, &str, u8)] = &[
    ("WeaponFireIterationsMod", "Multishot", "multishot", 100),
    (
        "WeaponCritDamageMod",
        "Critical Damage",
        "critical_damage",
        95,
    ),
    (
        "WeaponCritChanceMod",
        "Critical Chance",
        "critical_chance",
        92,
    ),
    ("WeaponStunChanceMod", "Status Chance", "status_chance", 78),
    (
        "WeaponPunctureDepthMod",
        "Punch Through",
        "punch_through",
        55,
    ),
    (
        "WeaponDamageAmountMod",
        "Damage",
        "base_damage_/_melee_damage",
        85,
    ),
    (
        "WeaponFireRateMod",
        "Fire Rate / Attack Speed",
        "fire_rate_/_attack_speed",
        76,
    ),
    ("WeaponReloadSpeedMod", "Reload Speed", "reload_speed", 48),
    ("WeaponZoomFovMod", "Zoom", "zoom", 8),
    (
        "WeaponClipMaxMod",
        "Magazine Capacity",
        "magazine_capacity",
        36,
    ),
    ("WeaponAmmoMaxMod", "Ammo Maximum", "ammo_maximum", 18),
    ("WeaponRecoilReductionMod", "Recoil", "recoil", 28),
    (
        "WeaponProjectileSpeedMod",
        "Projectile Speed",
        "projectile_speed",
        42,
    ),
    (
        "WeaponProcTimeMod",
        "Status Duration",
        "status_duration",
        38,
    ),
    (
        "WeaponArmorPiercingDamageMod",
        "Puncture Damage",
        "puncture_damage",
        24,
    ),
    ("WeaponSlashDamageMod", "Slash Damage", "slash_damage", 56),
    (
        "WeaponImpactDamageMod",
        "Impact Damage",
        "impact_damage",
        20,
    ),
    ("WeaponFireDamageMod", "Heat", "heat_damage", 72),
    ("WeaponFreezeDamageMod", "Cold", "cold_damage", 70),
    ("WeaponToxinDamageMod", "Toxin", "toxin_damage", 80),
    (
        "WeaponElectricityDamageMod",
        "Electricity",
        "electric_damage",
        68,
    ),
    ("WeaponMeleeRangeIncMod", "Range", "range", 90),
    ("ComboDurationMod", "Combo Duration", "combo_duration", 60),
    (
        "WeaponMeleeComboInitialBonusMod",
        "Initial Combo",
        "initial_combo",
        65,
    ),
    (
        "WeaponMeleeFinisherDamageMod",
        "Finisher Damage",
        "finisher_damage",
        24,
    ),
    (
        "SlideAttackCritChanceMod",
        "Slide Critical Chance",
        "critical_chance_on_slide_attack",
        30,
    ),
    (
        "WeaponFactionDamageGrineer",
        "Damage to Grineer",
        "damage_vs_grineer",
        62,
    ),
    (
        "WeaponFactionDamageCorpus",
        "Damage to Corpus",
        "damage_vs_corpus",
        52,
    ),
    (
        "WeaponFactionDamageInfested",
        "Damage to Infested",
        "damage_vs_infested",
        45,
    ),
    (
        "WeaponMeleeComboEfficiencyMod",
        "Heavy Attack Efficiency",
        "channeling_efficiency",
        48,
    ),
    (
        "WeaponMeleeComboBonusOnHitMod",
        "Additional Combo Count Chance",
        "chance_to_gain_extra_combo_count",
        55,
    ),
    (
        "WeaponMeleeComboPointsOnHitMod",
        "Chance to Gain Combo Count",
        "chance_to_gain_combo_count",
        60,
    ),
];
fn index(tag: &str) -> Option<usize> {
    let key = match tag {
        "WeaponMeleeDamageMod" => "WeaponDamageAmountMod",
        "WeaponMeleeFactionDamageGrineer" => "WeaponFactionDamageGrineer",
        "WeaponMeleeFactionDamageCorpus" => "WeaponFactionDamageCorpus",
        "WeaponMeleeFactionDamageInfested" => "WeaponFactionDamageInfested",
        _ => tag,
    };
    STATS.iter().position(|s| s.0 == key)
}
pub fn label(tag: &str) -> &str {
    index(tag).map_or(tag, |i| STATS[i].1)
}
fn delta(s: &DecodedStat) -> f64 {
    if s.tag == "WeaponPunctureDepthMod" && !s.is_non_percentage {
        s.value / 100.
    } else if s.is_multiplier {
        s.value - 1.
    } else {
        s.value
    }
}
pub fn display(s: &DecodedStat, scale: f64) -> String {
    format!("{} {}", display_value(s, scale), label(&s.tag))
}
pub fn display_value(s: &DecodedStat, scale: f64) -> String {
    let v = delta(s) * scale;
    match s.tag.as_str() {
        "WeaponPunctureDepthMod" | "WeaponMeleeRangeIncMod" => format!("{v:+.2} m"),
        "ComboDurationMod" => format!("{v:+.2} s"),
        "WeaponMeleeComboInitialBonusMod" => format!("{v:+.2}"),
        "WeaponMeleeComboPointsOnHitMod" => format!("{:+.1}%", -v),
        _ if s.is_multiplier => format!("{:.2}×", 1. + v),
        _ if s.is_non_percentage => format!("{v:+.2}"),
        _ => format!("{v:+.1}%"),
    }
}
fn signature(rolled: bool, stats: impl Iterator<Item = (Option<usize>, bool)>) -> Option<u64> {
    let mut key = u64::from(rolled) << 63;
    let mut codes = [0u8; 4];
    for (slot, (i, positive)) in stats.enumerate() {
        let code = u8::try_from(i? + 1).ok()?;
        *codes.get_mut(slot)? = code | if positive { 0 } else { 128 };
    }
    codes.sort_unstable();
    key |= u64::from(u32::from_le_bytes(codes));
    Some(key)
}
pub(crate) fn auction_signature(a: &RivenAuction) -> Option<u64> {
    signature(
        a.re_rolls()? > 0,
        a.attributes()
            .iter()
            .map(|a| (STATS.iter().position(|s| s.2 == a.url_name), a.positive)),
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Estimate {
    pub median: u32,
    pub low: u32,
    pub high: u32,
    pub count: usize,
    pub exact: bool,
}
impl Estimate {
    pub fn reliable(self) -> bool {
        self.exact && self.count >= MIN_LISTINGS && self.high <= self.low.saturating_mul(2)
    }
    pub fn confidence(self) -> &'static str {
        if !self.reliable() {
            "Low"
        } else if self.count >= 10 && self.high <= self.low.saturating_add(self.low / 2) {
            "Higher"
        } else {
            "Moderate"
        }
    }
}
fn estimate(r: &DecodedRiven, list: &RivenListings) -> Option<Estimate> {
    let key = signature(
        r.rerolls > 0,
        r.stats.iter().map(|s| (index(&s.tag), s.is_buff())),
    )?;
    let mut exact = Vec::new();
    let mut close = Vec::new();
    let codes = (key as u32).to_le_bytes();
    for &(candidate, price) in &list.rolls {
        if price == 0 || key >> 63 != candidate >> 63 {
            continue;
        }
        if candidate == key {
            exact.push(price);
            continue;
        }
        let other = (candidate as u32).to_le_bytes();
        let same_shape = codes
            .iter()
            .zip(other)
            .all(|(&a, b)| (a == 0) == (b == 0) && (a == b || (a < 128 && b < 128)));
        if same_shape
            && codes
                .iter()
                .filter(|&&c| c > 0 && c < 128 && other.contains(&c))
                .count()
                >= 2
        {
            close.push(price);
        }
    }
    let matched = exact.len() >= 3;
    if !matched {
        exact.append(&mut close);
        if exact.len() < MIN_LISTINGS {
            return None;
        }
    }
    exact.sort_unstable();
    let n = exact.len();
    Some(Estimate {
        median: exact[n / 2].midpoint(exact[(n - 1) / 2]),
        low: exact[n / 4],
        high: exact[n - 1 - n / 4],
        count: n,
        exact: matched,
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Excellent,
    Keep,
    Reroll,
    Sell,
    CheckOffers,
    Review,
    Dissolve,
}
impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Excellent => "Excellent",
            Self::Keep => "Keep",
            Self::Reroll => "Reroll",
            Self::Sell => "Sell",
            Self::CheckOffers => "Check offers",
            Self::Review => "Review",
            Self::Dissolve => "Dissolve candidate",
        }
    }
}
#[derive(Default, Clone, Copy)]
pub struct Market<'a> {
    pub bulk: Option<&'a RivenBulkStats>,
    pub listings: Option<&'a RivenListings>,
    pub listings_current: bool,
    pub bulk_current: bool,
}
pub struct Inventory {
    pub catalogue: RivenCatalogue,
    pub weapons: std::collections::BTreeSet<String>,
}
impl Inventory {
    pub fn local() -> Self {
        Self {
            catalogue: RivenCatalogue::local(),
            weapons: crate::OwnedInventory::open().known_weapons(),
        }
    }
    pub fn assess(&self, r: &DecodedRiven, prefs: &RivenSettings, market: Market<'_>) -> Advice {
        evaluate(r, &self.catalogue, prefs, market, Some(&self.weapons))
    }
}
pub fn cycle_cost(rerolls: i64, locked: bool) -> u32 {
    let price =
        [900, 1000, 1200, 1400, 1700, 2000, 2350, 2750, 3150, 3500][rerolls.clamp(0, 9) as usize];
    if locked {
        price * 2
    } else {
        price
    }
}
pub fn stat_grade(deviation: f64, positive: bool) -> &'static str {
    let benefit = if positive { deviation } else { -deviation };
    if benefit >= 8. {
        "S"
    } else if benefit >= 4. {
        "A"
    } else if benefit >= 0. {
        "B"
    } else if benefit >= -4. {
        "C"
    } else if benefit >= -8. {
        "D"
    } else {
        "F"
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Modifier {
    pub deviation: Option<f64>,
    pub points: f64,
}
impl Modifier {
    pub fn grade(self, stat: &DecodedStat) -> &'static str {
        self.deviation
            .map_or("?", |v| stat_grade(v, stat.is_buff()))
    }
}

pub struct Advice {
    pub owned: bool,
    pub pinned: bool,
    pub alternate: Option<(Build, u8)>,
    pub other_setup: Option<(&'static Profile, u8)>,
    pub modifiers: Vec<Modifier>,
    pub protected: bool,
    pub cost: u32,
    pub lock_cost: u32,
    pub build: Option<Build>,
    pub tier: Option<String>,
    pub priority: Option<u8>,
    pub estimate: Option<Estimate>,
    pub profile: Option<&'static Profile>,
    pub roll: Option<u8>,
    pub action: Action,
    pub why: &'static str,
    pub sold: Option<u32>,
    pub popularity: Option<u32>,
    pub conflict: bool,
    pub synergy: bool,
}
fn score(
    r: &DecodedRiven,
    p: &Profile,
    build: Build,
    cat: &RivenCatalogue,
    mut details: Option<&mut Vec<Modifier>>,
) -> Option<(u8, bool)> {
    let buffs = r.stats.iter().filter(|s| s.is_buff()).count();
    let curses = r.stats.len() - buffs;
    if !(2..=3).contains(&buffs) || curses > 1 || !(0..=8).contains(&r.rank) || r.rerolls < 0 {
        return None;
    }
    let mut points = 0.;
    let mut seen = 0u64;
    let mut crit_buffs = 0;
    for s in &r.stats {
        let i = index(&s.tag)?;
        if seen & (1 << i) != 0 || delta(s) == 0. || !s.value.is_finite() {
            return None;
        }
        seen |= 1 << i;
        let (tag, _, _, base) = STATS[i];
        let weight = match tag {
            "WeaponCritDamageMod" | "WeaponCritChanceMod" => {
                if s.is_buff() {
                    crit_buffs += 1;
                }
                40. + (base as f64 - 40.) * p.critical()
            }
            "WeaponStunChanceMod" => 30. + 48. * (p.status / 35.).min(1.),
            _ => base as f64,
        };
        let weight = build.weight(tag, weight, r, p);
        let coarse = s.deviation.is_none() && s.is_non_percentage && delta(s).abs() < 0.125;
        let quality =
            crate::riven_decode::relative_strength(r, s, cat, buffs, curses).filter(|_| !coarse);
        let bonus = quality.unwrap_or_default() * 0.5;
        let change = if s.is_buff() {
            (weight + bonus) / buffs as f64
        } else {
            match tag {
                "WeaponCritChanceMod" if build == Build::Attrition => 8.,
                "WeaponCritDamageMod" if build == Build::Attrition => 0.,
                "WeaponMeleeFinisherDamageMod" if matches!(build, Build::Combo | Build::Heavy) => {
                    2.
                }
                "WeaponZoomFovMod" => 4.,
                "WeaponFireIterationsMod"
                | "WeaponCritDamageMod"
                | "WeaponCritChanceMod"
                | "WeaponStunChanceMod"
                | "WeaponDamageAmountMod"
                | "WeaponMeleeRangeIncMod" => -42. - bonus,
                "WeaponReloadSpeedMod" if weight >= 70. => -22. - bonus,
                "WeaponReloadSpeedMod" => -10. - bonus,
                _ => -weight * 0.32 - bonus,
            }
        };
        points += change;
        if let Some(v) = details.as_mut() {
            v.push(Modifier {
                deviation: quality,
                points: change,
            });
        }
    }
    let synergy = !matches!(build, Build::Attrition | Build::Status)
        && crit_buffs == 2
        && p.critical() >= 0.5;
    if synergy {
        points += 6.;
    }
    Some((points.round().clamp(0., 100.) as u8, synergy))
}
/// For callers supplying fresh snapshots. Use Inventory::assess with cached data.
pub fn advise(
    r: &DecodedRiven,
    cat: &RivenCatalogue,
    settings: &RivenSettings,
    bulk: Option<&RivenBulkStats>,
    listed: Option<&RivenListings>,
) -> Advice {
    evaluate(
        r,
        cat,
        settings,
        Market {
            bulk,
            listings: listed,
            bulk_current: true,
            listings_current: true,
        },
        None,
    )
}
fn evaluate(
    r: &DecodedRiven,
    cat: &RivenCatalogue,
    settings: &RivenSettings,
    market: Market<'_>,
    weapons: Option<&std::collections::BTreeSet<String>>,
) -> Advice {
    let Market {
        bulk,
        listings: listed,
        listings_current,
        bulk_current,
    } = market;
    let options = profiles(&r.weapon_name);
    let best = options.iter().max_by_key(|p| p.potential());
    let owned_variant = |p: &Profile| weapons.is_some_and(|names| names.contains(&p.name));
    let preferred = options
        .iter()
        .filter(|p| owned_variant(p) && !p.mode.starts_with("Incarnon"))
        .max_by_key(|p| p.potential());
    let pinned_profile = settings
        .setups
        .get(&r.weapon_name)
        .and_then(|key| options.iter().find(|p| p.title() == *key));
    let pinned = pinned_profile.is_some();
    let profile = pinned_profile.or(preferred).or(best);
    let owned = profile.is_some_and(owned_variant);
    let protected = settings.protected.contains(&r.weapon_unique_name);
    let mut modifiers = Vec::new();
    let build = profile.map(|p| Build::select(r, p, settings.builds.get(&r.weapon_name)));
    let tier = profile
        .and_then(|p| settings.tiers.get(&p.name.to_lowercase()))
        .or_else(|| settings.tiers.get(&r.weapon_name.to_lowercase()))
        .cloned();
    let rank = tier.as_deref().and_then(tier_score);
    let scored = profile
        .zip(build)
        .and_then(|(p, b)| score(r, p, b, cat, Some(&mut modifiers)));
    let roll = scored.map(|s| s.0);
    if roll.is_none() {
        modifiers.clear();
    }
    let synergy = scored.is_some_and(|s| s.1);
    let alternate = profile.zip(roll).and_then(|(p, base)| {
        Build::options(r)
            .iter()
            .copied()
            .filter(|b| Some(*b) != build)
            .filter_map(|b| Some((b, score(r, p, b, cat, None)?.0)))
            .filter(|(_, v)| *v >= 65 && *v > base && (base < 65 || *v >= base + 10))
            .max_by_key(|(_, v)| *v)
    });
    let other_setup = roll
        .filter(|&v| v < 65 && alternate.is_none())
        .and_then(|_| {
            let b = build?;
            options
                .iter()
                .filter_map(|p| {
                    let (v, _) = score(r, p, b, cat, None)?;
                    (v >= 65).then_some((p, v))
                })
                .max_by_key(|(p, v)| (*v, owned_variant(p)))
        });
    let sold = bulk.and_then(|b| b.median_plat(r.mod_category, &r.weapon_name, r.rerolls > 0));
    let popularity = bulk.and_then(|b| b.popularity(r.mod_category, &r.weapon_name, r.rerolls > 0));
    let estimate = roll.and_then(|_| listed.and_then(|l| estimate(r, l)));
    let keep = settings.keep_plat.clamp(1, 100);
    let conflict = listed.is_some_and(|l| {
        l.floor.is_some_and(|f| {
            sold.is_some_and(|v| v > 0 && f > v.saturating_mul(5))
                || l.ceiling.is_some_and(|c| c > f.saturating_mul(10))
                || f < keep
                    && [sold, l.median, estimate.map(|s| s.median), l.ceiling]
                        .into_iter()
                        .flatten()
                        .any(|v| v >= keep)
        })
    });
    let potential = profile.map(Profile::potential);
    let comparable = estimate.filter(|e| listings_current && e.reliable());
    let target = settings.sell_plat.max(keep);
    let weak_market = bulk_current
        && comparable.is_some_and(|e| e.high < keep)
        && listed.is_some_and(|l| {
            l.sample >= MIN_LISTINGS
                && !l.ceiling_low_confidence
                && l.ceiling.is_some_and(|c| c < keep)
                && l.median.is_some_and(|m| m < keep)
        })
        && sold.is_some_and(|s| s > 0 && s < keep)
        && popularity.is_some_and(|p| p <= 3)
        && !conflict;
    use Action::*;
    let (action, why) = match (roll, potential) {
        _ if protected => (
            Keep,
            "Protected family. Excluded from sale, reroll and disposal suggestions.",
        ),
        (Some(90..), Some(75..)) => (Excellent, "Strong roll and strong weapon potential."),
        (Some(65..), _) => (Keep, "The bonuses work well on this setup."),
        (None, _) | (_, None) => (Review, "Missing weapon data or unsupported stats."),
        _ if alternate.is_some() => (
            Review,
            "Another build suits these stats. Check it before spending Kuva.",
        ),
        _ if other_setup.is_some() => (
            Review,
            "This roll works on another setup. Check availability before cycling.",
        ),
        _ if comparable.is_some_and(|e| e.low >= target) => (
            Sell,
            "Comparable asking prices meet your target. Verify the individual offers.",
        ),
        _ if r.rerolls == 0
            && (sold.is_some_and(|v| v >= target)
                || listed.is_some_and(|l| {
                    !l.ceiling_low_confidence && l.floor.is_some_and(|v| v >= target)
                })
                || estimate.is_some_and(|e| e.median >= target)) =>
        {
            (
                CheckOffers,
                "Check unrolled offers first. Cycling changes its market category.",
            )
        }
        _ if rank.is_some_and(|t| t >= 85) => (
            Reroll,
            "High imported tier and a weak roll. Check the build before spending Kuva.",
        ),
        (_, Some(75..)) => (
            Reroll,
            "Strong setup with room to improve this roll. Check trade data first.",
        ),
        _ if sold.is_some_and(|v| v >= target) => (
            CheckOffers,
            "Historical sales meet your target. Comparable asks have not confirmed this roll.",
        ),
        (Some(0..=34), _)
            if rank.is_none_or(|t| t < 45)
                && r.rerolls > 0
                && !owned
                && !options.iter().any(|p| p.mode.starts_with("Incarnon"))
                && modifiers.iter().all(|m| m.deviation.is_some())
                && settings.show_dissolve
                && weak_market
                && best.is_some_and(|p| p.potential() < 40) =>
        {
            (
                Dissolve,
                "Weak roll, low potential across known setups and low prices. Verify in game.",
            )
        }
        _ if conflict => (
            Review,
            "Prices disagree. Check similar rolls before trading.",
        ),
        (Some(50..), _) => (
            Review,
            "Marginal fit. Compare the weaker modifiers with the suggested targets.",
        ),
        _ => (
            Review,
            "Weak fit. Market evidence is insufficient for a sale or disposal.",
        ),
    };
    Advice {
        profile,
        roll,
        action,
        why,
        sold,
        popularity,
        estimate,
        build,
        tier,
        priority: priority(action, roll, potential, rank),
        conflict,
        synergy,
        modifiers,
        owned,
        pinned,
        alternate,
        other_setup,
        protected,
        cost: cycle_cost(r.rerolls, false),
        lock_cost: cycle_cost(r.rerolls, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RivenModCategory::{Pistol, Shotgun};
    fn stat(tag: &str, value: f64) -> DecodedStat {
        DecodedStat {
            tag: tag.into(),
            value,
            is_positive: value > 0.,
            is_multiplier: false,
            deviation: None,
            is_non_percentage: false,
        }
    }
    fn strun() -> DecodedRiven {
        DecodedRiven {
            weapon_name: "Strun".into(),
            weapon_unique_name: "strun".into(),
            mod_category: Shotgun,
            polarity: None,
            mastery_req: Some(14),
            rank: 0,
            rerolls: 8,
            stats: vec![
                stat("WeaponCritDamageMod", 10.6),
                stat("WeaponPunctureDepthMod", 34.2),
                stat("WeaponFireIterationsMod", 14.8),
                stat("WeaponReloadSpeedMod", -4.6),
            ],
        }
    }
    #[test]
    fn strun_legacy_scan_and_conflicting_market() {
        let r = strun();
        let cat = RivenCatalogue::from_parts_for_test(
            vec![],
            vec![(
                Shotgun,
                vec![
                    ("WeaponCritDamageMod".into(), 0.01),
                    ("WeaponPunctureDepthMod".into(), 0.03),
                    ("WeaponFireIterationsMod".into(), 0.0133),
                    ("WeaponReloadSpeedMod".into(), 0.005555),
                ],
            )],
        );
        let market:RivenListings=serde_json::from_str(r#"{"floor":10,"ceiling":17000,"ceiling_low_confidence":false,"verdict":"LikelyDissolve"}"#).unwrap();
        let bulk = RivenBulkStats::from_entries_for_test(vec![
            (Shotgun, "Strun".into(), true, 200),
            (Shotgun, "Strun".into(), false, 40),
        ]);
        let mut prefs = RivenSettings {
            show_dissolve: true,
            ..Default::default()
        };
        let a = advise(&r, &cat, &prefs, Some(&bulk), Some(&market));
        assert_eq!(a.sold, Some(200));
        assert!(a.conflict);
        assert_eq!(a.action, Action::Keep);
        assert_eq!(a.roll, Some(76));
        assert_eq!(grade(a.profile.map(Profile::potential)), "S");
        assert_eq!(display(&r.stats[1], 1.), "+0.34 m Punch Through");
        assert_eq!(display(&r.stats[1], 9.), "+3.08 m Punch Through");
        assert_eq!(display(&r.stats[2], 1.), "+14.8% Multishot");
        prefs
            .setups
            .insert("Strun".into(), "Strun · Normal Attack".into());
        let b = advise(&r, &cat, &prefs, None, None);
        assert!(b.roll < a.roll);
        assert_eq!(b.profile.unwrap().name, "Strun");
    }
    #[test]
    fn old_scans_handle_flat_combo_and_reverse_signs() {
        let mut initial = stat("WeaponMeleeComboInitialBonusMod", 5.05);
        initial.is_multiplier = true;
        assert_eq!(display(&initial, 1.), "+4.05 Initial Combo");
        assert!(!stat("WeaponRecoilReductionMod", 6.).is_buff());
        assert!(stat("WeaponRecoilReductionMod", -6.).is_buff());
        let chance = stat("WeaponMeleeComboPointsOnHitMod", 10.);
        assert!(!chance.is_buff());
        assert_eq!(display(&chance, 1.), "-10.0% Chance to Gain Combo Count");
    }

    #[test]
    fn same_stats_require_correct_signs_and_reroll_state() {
        let mut r = strun();
        r.stats = vec![
            stat("WeaponCritDamageMod", 10.),
            stat("WeaponFireIterationsMod", 12.),
        ];
        let auction:RivenAuction=serde_json::from_str(r#"{"is_direct_sell":true,"owner":{"status":"online"},"item":{"re_rolls":2,"attributes":[{"url_name":"multishot","positive":true,"value":95},{"url_name":"critical_damage","positive":true,"value":75}]}}"#).unwrap();
        let key = auction_signature(&auction).unwrap();
        let mut list = crate::evaluate_riven_price(&[], time::OffsetDateTime::UNIX_EPOCH);
        list.rolls = vec![(key, 50); 2];
        assert_eq!(estimate(&r, &list), None);
        list.rolls.extend([(key, 50), (key, 50), (key, 300)]);
        assert_eq!(
            estimate(&r, &list).map(|e| (e.median, e.count)),
            Some((50, 5))
        );
        r.rerolls = 0;
        assert_eq!(estimate(&r, &list), None);
        r.rerolls = 2;
        r.stats[1].is_positive = false;
        assert_eq!(estimate(&r, &list), None);
    }
    #[test]
    fn weak_roll_actions_and_incomplete_data() {
        let mut r = strun();
        r.stats = vec![stat("WeaponZoomFovMod", 1.), stat("WeaponAmmoMaxMod", 2.)];
        let cat = RivenCatalogue::empty();
        let mut prefs = RivenSettings::default();
        assert_eq!(advise(&r, &cat, &prefs, None, None).action, Action::Reroll);
        r.weapon_name = "Acrid".into();
        r.mod_category = Pistol;
        let bulk = RivenBulkStats::from_entries_for_test(vec![(Pistol, "Acrid".into(), true, 8)]);
        let mut market = RivenListings {
            history: vec![],
            floor: Some(6),
            median: Some(8),
            ceiling: Some(10),
            sample: 10,
            rolls: vec![],
            ceiling_low_confidence: false,
        };
        let action = |r: &DecodedRiven, prefs: &RivenSettings, m: &RivenListings| {
            advise(r, &cat, prefs, Some(&bulk), Some(m)).action
        };
        assert_eq!(action(&r, &prefs, &market), Action::Review);
        prefs.show_dissolve = true;
        assert_eq!(action(&r, &prefs, &market), Action::Review);
        for s in &mut r.stats {
            s.deviation = Some(0.);
        }
        let key = signature(true, r.stats.iter().map(|s| (index(&s.tag), s.is_buff()))).unwrap();
        market.rolls = vec![(key, 8); 5];
        assert_eq!(action(&r, &prefs, &market), Action::Dissolve);
        assert_eq!(
            advise(&r, &cat, &prefs, None, Some(&market)).action,
            Action::Review
        );
        market.sample = 2;
        assert_eq!(action(&r, &prefs, &market), Action::Review);
        market.sample = 10;
        r.stats[0].tag = "Unknown".into();
        assert_eq!(action(&r, &prefs, &market), Action::Review);
    }

    #[test]
    fn modular_stats_and_saved_choices() {
        let mut r = strun();
        let mut prefs = RivenSettings::default();
        let cat = RivenCatalogue::empty();
        for chamber in [
            "Catchmoon",
            "Gaze",
            "Rattleguts",
            "Tombfinger",
            "Sporelacer",
            "Vermisplicer",
        ] {
            r.weapon_name = chamber.into();
            r.mod_category = crate::RivenModCategory::Kitgun;
            let setups = profiles(chamber);
            assert_eq!(setups.len(), 12);
            assert!(advise(&r, &cat, &prefs, None, None).roll.is_some());
        }
        r.weapon_name = "Catchmoon".into();
        prefs.setups.insert(
            r.weapon_name.clone(),
            "Catchmoon · Secondary · Splat / Killstream".into(),
        );
        let profile = advise(&r, &cat, &prefs, None, None).profile.unwrap();
        assert_eq!(
            (profile.crit, profile.multiplier, profile.status),
            (35., 2.3, 13.)
        );
        r.weapon_name = "Sepfahn".into();
        r.mod_category = crate::RivenModCategory::Zaw;
        prefs
            .setups
            .insert(r.weapon_name.clone(), "Sepfahn · Vargeet II Jai".into());
        let advice = advise(&r, &cat, &prefs, None, None);
        assert_eq!(advice.build, Some(Build::Combo));
        assert_eq!(advice.profile.unwrap().crit, 34.);
    }
    #[test]
    fn attrition_changes_critical_chance_penalty_only_when_selected() {
        let mut r = strun();
        r.weapon_name = "Felarx".into();
        r.stats = vec![
            stat("WeaponFireIterationsMod", 10.),
            stat("WeaponDamageAmountMod", 10.),
            stat("WeaponCritChanceMod", -5.),
        ];
        let cat = RivenCatalogue::empty();
        let mut prefs = RivenSettings::default();
        let normal = advise(&r, &cat, &prefs, None, None);
        prefs
            .builds
            .insert(r.weapon_name.clone(), Build::Attrition.label().into());
        let attrition = advise(&r, &cat, &prefs, None, None);
        assert!(attrition.roll > normal.roll);
        assert_eq!(attrition.roll, Some(100));
        assert_eq!(attrition.priority, None);
    }
    #[test]
    fn tier_import_validates_and_prioritizes_without_changing_roll() {
        use crate::riven_build::parse_tiers;
        assert!(parse_tiers("foo,Z").is_err());
        assert!(parse_tiers("Strun,B\nstrun,A").is_err());
        let mut prefs = RivenSettings::default();
        let mut r = strun();
        r.stats = vec![stat("WeaponZoomFovMod", 2.), stat("WeaponAmmoMaxMod", 4.)];
        prefs
            .setups
            .insert("Strun".into(), "Strun Prime · Normal Attack".into());
        let cat = RivenCatalogue::empty();
        let before = advise(&r, &cat, &prefs, None, None);
        assert_eq!(before.action, Action::Review);
        prefs.tiers = parse_tiers("Weapon,Tier\nStrun,D\nStrun Prime\ts").unwrap();
        let after = advise(&r, &cat, &prefs, None, None);
        assert_eq!(after.tier.as_deref(), Some("S"));
        assert_eq!(after.roll, before.roll);
        assert_eq!(after.action, Action::Reroll);
        assert!(after.priority.is_some());
    }
    #[test]
    fn comparable_asks_respect_penalties_and_prefer_exact_matches() {
        let mut r = strun();
        let key = |r: &DecodedRiven| {
            signature(true, r.stats.iter().map(|s| (index(&s.tag), s.is_buff()))).unwrap()
        };
        let exact = key(&r);
        r.stats[1] = stat("WeaponDamageAmountMod", 2.);
        let close = key(&r);
        r.stats[3] = stat("WeaponZoomFovMod", -2.);
        let other = key(&r);
        let mut l = crate::evaluate_riven_price(&[], time::OffsetDateTime::UNIX_EPOCH);
        l.rolls = vec![(other, 1); 20];
        assert_eq!(estimate(&strun(), &l), None);
        l.rolls.extend([(close, 75); 5]);
        let e = estimate(&strun(), &l).unwrap();
        assert_eq!((e.median, e.exact, e.confidence()), (75, false, "Low"));
        l.rolls.extend([(exact, 125); 10]);
        let e = estimate(&strun(), &l).unwrap();
        assert_eq!((e.median, e.count, e.confidence()), (125, 10, "Higher"));
    }

    #[test]
    fn owned_variants_precede_assumptions_and_explicit_setups_win() {
        let inv = Inventory {
            catalogue: RivenCatalogue::empty(),
            weapons: ["Strun Prime".into()].into(),
        };
        let mut prefs = RivenSettings::default();
        let r = strun();
        let a = inv.assess(&r, &prefs, Market::default());
        assert!(a.owned && !a.pinned);
        assert_eq!(a.profile.unwrap().title(), "Strun Prime · Normal Attack");
        assert!(a.other_setup.is_some());
        prefs
            .setups
            .insert("Strun".into(), "Strun Wraith · Incarnon Form".into());
        let b = inv.assess(&r, &prefs, Market::default());
        assert!(b.pinned && !b.owned);
        assert_eq!(b.action, Action::Keep);
    }
    #[test]
    fn avoid_rerolling_a_negative_crit_felarx() {
        let mut r = strun();
        r.weapon_name = "Felarx".into();
        r.stats = vec![
            stat("WeaponStunChanceMod", 104.6),
            stat("WeaponRecoilReductionMod", -94.),
            stat("WeaponFireIterationsMod", 121.5),
            stat("WeaponCritChanceMod", -74.5),
        ];
        let a = advise(
            &r,
            &RivenCatalogue::empty(),
            &RivenSettings::default(),
            None,
            None,
        );
        assert_eq!(a.action, Action::Review);
        assert_eq!(a.alternate.unwrap().0, Build::Attrition);
        assert!(a.priority.is_none());
    }
    #[test]
    fn protection_and_price_evidence_override_kuva() {
        let inv = Inventory {
            catalogue: RivenCatalogue::empty(),
            weapons: Default::default(),
        };
        let mut prefs = RivenSettings::default();
        let mut r = strun();
        r.rerolls = 0;
        r.stats = vec![stat("WeaponAmmoMaxMod", 1.), stat("WeaponZoomFovMod", 1.)];
        let key = signature(false, r.stats.iter().map(|s| (index(&s.tag), s.is_buff()))).unwrap();
        let mut l = crate::evaluate_riven_price(&[], time::OffsetDateTime::UNIX_EPOCH);
        l.rolls = vec![(key, 125); 5];
        let market = Market {
            listings: Some(&l),
            ..Default::default()
        };
        assert_eq!(inv.assess(&r, &prefs, market).action, Action::CheckOffers);
        let current = Market {
            listings_current: true,
            ..market
        };
        assert_eq!(inv.assess(&r, &prefs, current).action, Action::Sell);
        prefs.protected.insert(r.weapon_unique_name.clone());
        for prices in [Market::default(), current] {
            let a = inv.assess(&r, &prefs, prices);
            assert_eq!(a.action, Action::Keep);
            assert!(a.priority.is_none());
        }
    }
    #[test]
    fn strength_and_kuva_boundaries() {
        assert_eq!(stat_grade(-9., false), "S");
        assert_eq!(stat_grade(-9., true), "F");
        assert_eq!(stat_grade(0., true), "B");
        assert_eq!(cycle_cost(0, false), 900);
        assert_eq!(cycle_cost(8, true), 6300);
        assert_eq!(cycle_cost(9, false), 3500);
        assert_eq!(cycle_cost(90, true), 7000);
    }
}

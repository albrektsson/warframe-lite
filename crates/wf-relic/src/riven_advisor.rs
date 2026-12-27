//! Per-copy recommendations. See docs/specs/riven-advisor.md.
use crate::{
    riven_pricing::MIN_LISTINGS, DecodedRiven, DecodedStat, RivenBulkStats, RivenCatalogue,
    RivenListings,
};
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};
use wf_data::{config::RivenSettings, riven_market::RivenAuction};

#[derive(Debug, Deserialize)]
pub struct Profile {
    pub name: String,
    pub mode: String,
    pub crit: f64,
    pub multiplier: f64,
    pub status: f64,
    pub usage: Option<f64>,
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
    let v = delta(s) * scale;
    let value = match s.tag.as_str() {
        "WeaponPunctureDepthMod" | "WeaponMeleeRangeIncMod" => format!("{v:+.2} m"),
        "ComboDurationMod" => format!("{v:+.2} s"),
        "WeaponMeleeComboInitialBonusMod" => format!("{v:+.2}"),
        "WeaponMeleeComboPointsOnHitMod" => format!("{:+.1}%", -v),
        _ if s.is_multiplier => format!("{:.2}×", 1. + v),
        _ if s.is_non_percentage => format!("{v:+.2}"),
        _ => format!("{v:+.1}%"),
    };
    format!("{value} {}", label(&s.tag))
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
fn similar(r: &DecodedRiven, list: &RivenListings) -> Option<(u32, usize)> {
    let key = signature(
        r.rerolls > 0,
        r.stats.iter().map(|s| (index(&s.tag), s.is_buff())),
    )?;
    let mut prices: Vec<_> = list
        .rolls
        .iter()
        .filter_map(|&(k, p)| (k == key).then_some(p))
        .collect();
    let n = prices.len();
    if n < MIN_LISTINGS {
        return None;
    }
    prices.sort_unstable();
    Some((prices[n / 2].midpoint(prices[(n - 1) / 2]), n))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Excellent,
    Keep,
    Reroll,
    Sell,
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
            Self::Review => "Review",
            Self::Dissolve => "Dissolve candidate",
        }
    }
}
pub struct Advice {
    pub profile: Option<&'static Profile>,
    pub roll: Option<u8>,
    pub action: Action,
    pub why: &'static str,
    pub sold: Option<u32>,
    pub popularity: Option<u32>,
    pub similar: Option<(u32, usize)>,
    pub conflict: bool,
    pub factors: Vec<String>,
}
fn score(
    r: &DecodedRiven,
    p: &Profile,
    cat: &RivenCatalogue,
    factors: &mut Vec<String>,
) -> Option<u8> {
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
        let (tag, name, _, base) = STATS[i];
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
        let quality = crate::riven_decode::relative_strength(r, s, cat, buffs, curses);
        let bonus = quality.unwrap_or_default() * 0.5;
        let change = if s.is_buff() {
            (weight + bonus) / buffs as f64
        } else {
            match tag {
                "WeaponZoomFovMod" => 4.,
                "WeaponFireIterationsMod"
                | "WeaponCritDamageMod"
                | "WeaponCritChanceMod"
                | "WeaponStunChanceMod"
                | "WeaponDamageAmountMod"
                | "WeaponMeleeRangeIncMod" => -42. - bonus,
                "WeaponReloadSpeedMod" => -10. - bonus,
                _ => -weight * 0.32 - bonus,
            }
        };
        points += change;
        let detail = quality
            .map(|q| format!(" ({q:+.0}% vs nominal)"))
            .unwrap_or_default();
        factors.push(format!("{name} {change:+.1}{detail}"));
    }
    if crit_buffs == 2 && p.critical() >= 0.5 {
        points += 6.;
        factors.push("Critical chance and damage synergy +6".into());
    }
    Some(points.round().clamp(0., 100.) as u8)
}
pub fn advise(
    r: &DecodedRiven,
    cat: &RivenCatalogue,
    settings: &RivenSettings,
    bulk: Option<&RivenBulkStats>,
    listed: Option<&RivenListings>,
) -> Advice {
    let options = profiles(&r.weapon_name);
    let best = options.iter().max_by_key(|p| p.potential());
    let profile = settings
        .setups
        .get(&r.weapon_name)
        .and_then(|key| options.iter().find(|p| p.title() == *key))
        .or(best);
    let mut factors = Vec::new();
    let roll = profile.and_then(|p| score(r, p, cat, &mut factors));
    let sold = bulk.and_then(|b| b.median_plat(r.mod_category, &r.weapon_name, r.rerolls > 0));
    let popularity = bulk.and_then(|b| b.popularity(r.mod_category, &r.weapon_name, r.rerolls > 0));
    let similar = listed.and_then(|l| similar(r, l));
    let keep = settings.keep_plat.clamp(1, 100);
    let conflict = listed.is_some_and(|l| {
        l.floor.is_some_and(|f| {
            l.ceiling.is_some_and(|c| c > f.saturating_mul(10))
                || f < keep
                    && [sold, l.median, similar.map(|s| s.0), l.ceiling]
                        .into_iter()
                        .flatten()
                        .any(|v| v >= keep)
        })
    });
    let potential = profile.map(Profile::potential);
    let weak_market = listed.is_some_and(|l| {
        l.sample >= MIN_LISTINGS
            && !l.ceiling_low_confidence
            && l.ceiling.is_some_and(|c| c < keep)
            && l.median.is_some_and(|m| m < keep)
    }) && sold.is_some_and(|s| s > 0 && s < keep)
        && popularity.is_some_and(|p| p <= 3)
        && !conflict;
    use Action::*;
    let (action, why) = match (roll, potential) {
        (Some(90..), Some(75..)) => (Excellent, "Strong roll and strong weapon potential."),
        (Some(65..), _) => (Keep, "The bonuses work well on this setup."),
        (None, _) | (_, None) => (Review, "Missing weapon data or unsupported stats."),
        (_, Some(75..)) => (
            Reroll,
            "Strong setup with room to improve this roll. Check trade data first.",
        ),
        _ if sold.is_some_and(|v| v >= settings.sell_plat.max(keep)) => (
            Sell,
            "Historical sales meet your target. Check comparable offers.",
        ),
        (Some(0..=34), _)
            if settings.show_dissolve
                && weak_market
                && best.is_some_and(|p| p.potential() < 40) =>
        {
            (
                Dissolve,
                "Weak roll, low potential across known setups and low prices. Verify in game.",
            )
        }
        _ => (Review, "Check your build and the market before deciding."),
    };
    Advice {
        profile,
        roll,
        action,
        why,
        sold,
        popularity,
        similar,
        conflict,
        factors,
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
        list.rolls = vec![(key, 50); 4];
        assert_eq!(similar(&r, &list), None);
        list.rolls.push((key, 300));
        assert_eq!(similar(&r, &list), Some((50, 5)));
        r.rerolls = 0;
        assert_eq!(similar(&r, &list), None);
        r.rerolls = 2;
        r.stats[1].is_positive = false;
        assert_eq!(similar(&r, &list), None);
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
}

//! Offline inventory audit. Reads existing scans, preferences and market caches.
use std::collections::HashMap;
use wf_data::config::Config;
use wf_relic::{
    riven_advisor::{self, Inventory, Market},
    riven_weapon_slugs, OwnedInventory, RivenBulkStats,
};
fn main() -> anyhow::Result<()> {
    let config = Config::load(&Config::default_path()?)?;
    let platform = &config.market_platform;
    let inv = Inventory::local();
    let market = wf_relic::riven_price_cache(platform);
    let slugs = riven_weapon_slugs::local(platform);
    let sales = (platform == "pc").then(RivenBulkStats::local).flatten();
    let mut copies = HashMap::new();
    let mut rivens = OwnedInventory::open().rivens();
    rivens.sort_by(|a, b| a.weapon_name.cmp(&b.weapon_name));
    println!("Weapon\tCopy\tAction\tRoll /100\tSetup\tBuild\tOwned in scan\tAlternative\tRerolls\tKuva priority\tNext Kuva\tLocked Kuva\tHistorical median (p)\tReliable ask (p)\tPrice conflict\tReason\tTargets\tRank 8 estimates and strength grades");
    for r in &rivens {
        let copy = copies.entry(&r.weapon_unique_name).or_insert(0);
        *copy += 1;
        let cached = slugs
            .get(&r.weapon_unique_name)
            .and_then(|slug| market.get(slug));
        let evidence = Market {
            bulk: sales.as_ref().map(|(b, _)| b),
            bulk_current: sales.as_ref().is_some_and(|(_, fresh)| *fresh),
            listings: cached.as_ref().map(|e| &e.value),
            listings_current: cached
                .as_ref()
                .is_some_and(|e| e.age() < wf_relic::SIX_HOURS),
        };
        let a = inv.assess(r, &config.riven_advisor, evidence);
        let stats = r
            .stats
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let grade = a.modifiers.get(i).map_or("?", |m| m.grade(s));
                format!(
                    "{} [{}]",
                    riven_advisor::display(s, 9. / (r.rank.clamp(0, 8) + 1) as f64),
                    grade
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let alternative = a
            .alternate
            .map(|(b, v)| format!("{} {v}", b.label()))
            .or_else(|| a.other_setup.map(|(p, v)| format!("{} {v}", p.title())))
            .unwrap_or_default();
        let fields = [
            r.weapon_name.clone(),
            copy.to_string(),
            a.action.label().into(),
            a.roll.map(|v| v.to_string()).unwrap_or_default(),
            a.profile.map(|p| p.title()).unwrap_or_default(),
            a.build.map_or("", |b| b.label()).into(),
            if a.owned { "Yes" } else { "Unknown" }.into(),
            alternative,
            r.rerolls.to_string(),
            a.priority.map(|v| v.to_string()).unwrap_or_default(),
            a.cost.to_string(),
            a.lock_cost.to_string(),
            a.sold.map(|v| v.to_string()).unwrap_or_default(),
            a.estimate
                .filter(|e| e.reliable() && evidence.listings_current)
                .map(|e| e.median.to_string())
                .unwrap_or_default(),
            a.conflict.to_string(),
            a.why.to_string(),
            a.build.map_or("", |b| b.targets(r)).into(),
            format!("Rank 8 · {stats}"),
        ];
        println!("{}", fields.join("\t"));
    }
    Ok(())
}

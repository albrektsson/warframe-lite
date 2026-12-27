//! The synthetic panels shown while the overlay is being placed, and `reward-png`.

use anyhow::{Context, Result};
use wf_data::config::Config;
use wf_data::{http_client, worldstate};
use wf_data::market::MarketClient;

use crate::catalogues::{load_mastery, load_vaulted};
use crate::relics::reward_rows;
use crate::screen::DemoPanels;

/// Render the reward-result overlay panel from a demo evaluation, to a PNG.
pub(crate) async fn reward_png(config: &Config) -> Result<()> {
    let names: Vec<String> = vec![
        "Titania Prime Blueprint".into(),
        "Volnus Prime Blueprint".into(),
        "Vadarya Prime Recelve".into(),
        "| Zaktl Prime Barrel".into(),
    ];
    println!("\n== Rendering reward panel ==");
    let client = http_client();
    let index = wf_relic::ItemIndex::load_cached(&client, &config.market_platform).await?;
    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache(&config.market_platform);
    let vaulted = load_vaulted(&client, &index).await;
    let evals = wf_relic::evaluate_cached(
        &names,
        &index,
        &market,
        &cache,
        wf_relic::PriceOpts::default(),
        &vaulted,
    )
    .await;

    let mastery = load_mastery(config, &client).await;
    let owned_parts = wf_relic::OwnedInventory::open().parts();
    let wishlist = wf_relic::wishlist::load();
    let font = wf_overlay::load_font()?;
    let canvas =
        wf_overlay::render_reward_panel(&reward_rows(&evals, &mastery, &owned_parts, &wishlist), &font);
    let img = image::RgbaImage::from_raw(canvas.width, canvas.height, canvas.buf)
        .context("canvas -> image")?;
    let out = "reward.png";
    img.save(out).map_err(|e| anyhow::anyhow!("saving {out}: {e}"))?;
    println!("  {}x{} reward panel saved to {out}", img.width(), img.height());
    Ok(())
}

/// Curated item names run through the real eval/mastery/owned-parts/wishlist
/// pipeline for the overlay's demo mode — same pattern as [`reward_png`], but
/// using clean names (not deliberately-garbled OCR text) since these render
/// straight into a live preview rather than exercising fuzzy matching.
/// Whether a given row actually lands on "vaulted"/"wishlisted"/"no price"
/// depends on the current player's live mastery/wishlist/vaulted state, so
/// coverage of those categories is pipeline-driven, not guaranteed.
const DEMO_REWARD_NAMES: &[&str] = &[
    "Volt Prime Systems",
    "Nyx Prime Chassis",
    "Loki Prime Neuroptics",
    "Ash Prime Blueprint",
];

/// Build [`DemoPanels`]: [`DEMO_REWARD_NAMES`] run through the real eval
/// pipeline (mirrors [`reward_png`]) for the reward panel, plus a small fixed
/// spread of synthetic Fissures for the fissures panel.
pub(crate) async fn build_demo_panels(config: &Config, client: &reqwest::Client) -> Result<DemoPanels> {
    let names: Vec<String> = DEMO_REWARD_NAMES.iter().map(|s| s.to_string()).collect();
    let index = wf_relic::ItemIndex::load_cached(client, &config.market_platform).await?;
    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache(&config.market_platform);
    let vaulted = load_vaulted(client, &index).await;
    let evals =
        wf_relic::evaluate_cached(&names, &index, &market, &cache, wf_relic::PriceOpts::default(), &vaulted)
            .await;
    let mastery = load_mastery(config, client).await;
    let owned_parts = wf_relic::OwnedInventory::open().parts();
    let wishlist = wf_relic::wishlist::load();
    Ok(DemoPanels {
        reward_rows: reward_rows(&evals, &mastery, &owned_parts, &wishlist),
        fissures: demo_fissures(),
    })
}

/// Synthetic active Fissures for demo mode's fissures-panel state: a small
/// fixed spread of tiers/mission types — including a Steel Path and a Void
/// Storm fissure — so the panel's badge colors and layout are all visible at
/// once. Expiry is far enough out to outlast any demo session.
fn demo_fissures() -> worldstate::WorldState {
    let expiry = (time::OffsetDateTime::now_utc() + time::Duration::hours(6))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    let fissure = |node: &str, mission_type: &str, tier: &str, is_hard: bool, is_storm: bool| {
        worldstate::Fissure {
            node: node.to_string(),
            mission_type: mission_type.to_string(),
            tier: tier.to_string(),
            is_hard,
            is_storm,
            expiry: expiry.clone(),
        }
    };
    worldstate::WorldState {
        fissures: vec![
            fissure("Hepit (Void)", "Capture", "Axi", false, false),
            fissure("Ukko (Void)", "Exterminate", "Neo", true, false),
            fissure("Override (Void)", "Void Storm", "Requiem", false, true),
            fissure("Cambria (Void)", "Survival", "Lith", false, false),
        ],
    }
}

#[cfg(test)]
mod demo_fissures_tests {
    use super::demo_fissures;

    #[test]
    fn every_synthetic_fissure_is_active() {
        let ws = demo_fissures();
        assert!(!ws.fissures.is_empty());
        assert!(ws.fissures.iter().all(|f| f.active()));
    }

    #[test]
    fn covers_a_steel_path_and_a_void_storm_fissure() {
        let ws = demo_fissures();
        assert!(ws.fissures.iter().any(|f| f.is_hard), "expected a Steel Path fissure");
        assert!(ws.fissures.iter().any(|f| f.is_storm), "expected a Void Storm fissure");
    }
}

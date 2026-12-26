//! The catalogues a command can do without, with what to use when one can't be loaded.

use std::collections::HashMap;

use wf_data::config::Config;

/// Load the Prime Part catalogue (cached), empty if unavailable.
pub(crate) async fn load_quantities(client: &reqwest::Client) -> wf_relic::PartQuantities {
    wf_relic::PartQuantities::load_cached(client).await.unwrap_or_else(|e| {
        tracing::warn!("Prime Part catalogue load failed: {e:#}");
        wf_relic::PartQuantities::empty()
    })
}

/// Load the player's mastered set (cached), unknown without an account id or a
/// readable profile.
pub(crate) async fn load_mastery(config: &Config, client: &reqwest::Client) -> wf_relic::MasterySet {
    mastery_with(config, client, &load_quantities(client).await).await
}

/// [`load_mastery`], for callers that already have the Prime Part catalogue.
pub(crate) async fn mastery_with(
    config: &Config,
    client: &reqwest::Client,
    quantities: &wf_relic::PartQuantities,
) -> wf_relic::MasterySet {
    let (mastery, _) = wf_relic::mastery::load(client, config.account_id.as_deref(), quantities).await;
    if let Some(why) = mastery.unknown_because() {
        let hint = if config.account_id.is_none() { "; see `wf-lite detect-account`" } else { "" };
        tracing::warn!("mastery unknown, treating every Prime as if unmastered: {why}{hint}");
    }
    mastery
}

/// Best-effort reward-name → vaulted-status lookup (see
/// [`wf_relic::vaulted_rewards`]): loads the cached relic drop tables and
/// joins them against `items`. An empty map (no vaulted badges shown) is
/// returned if the relic tables can't be loaded, so the reward panel still
/// renders normally.
pub(crate) async fn load_vaulted(client: &reqwest::Client, items: &wf_relic::ItemIndex) -> HashMap<String, bool> {
    match wf_relic::RelicIndex::load_cached(client).await {
        Ok(relics) => wf_relic::vaulted_rewards(&relics, items),
        Err(e) => {
            tracing::warn!("relic table load failed ({e:#}); vaulted status unavailable");
            HashMap::new()
        }
    }
}

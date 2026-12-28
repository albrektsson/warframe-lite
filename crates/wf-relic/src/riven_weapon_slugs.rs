//! Disk-cached wrapper around [`wf_data::riven_market::weapon_catalogue`] —
//! `GET /v2/riven/weapons`, whose `game_ref -> slug` map is the join key
//! `wf-browse` needs to fire the Rivens tab's lazy per-weapon Verdict fetch
//! (ADR-0020, see `riven_verdict_targets`). Originally fetched fresh on
//! every launch with no cache of its own — the reasoning being that it isn't
//! the endpoint ADR-0020's rate limiter scopes to, and is small (~400
//! entries). That reasoning missed that the endpoint can still 429 on its
//! own (confirmed live, 2026-08-17), and with no cache to fall back on, a
//! single rate-limited launch left `riven_slug_by_weapon` empty for the
//! *whole session* — starving every weapon's live Verdict fetch, since
//! `riven_verdict_targets` has nothing to query without this map. Mirrors
//! [`crate::riven_catalogue::RivenCatalogue::load_cached`]'s weekly TTL /
//! stale-served-on-failure pattern exactly.

use std::collections::HashMap;

const CACHE_FILE: &str = "riven-market-weapon-slugs-v1.json";

pub fn local(platform: &str) -> HashMap<String,String> {
    let file = crate::market_file(platform, CACHE_FILE);
    wf_data::cache::load_blob(&file).map(|entry| entry.value).unwrap_or_default()
}

async fn fetch(client: &reqwest::Client, platform: &str) -> anyhow::Result<HashMap<String, String>> {
    let weapons = wf_data::riven_market::weapon_catalogue(client, platform).await?;
    let weapons = crate::wfcd::non_empty("riven weapon slugs", weapons)?;
    Ok(weapons.into_iter().map(|w| (w.game_ref, w.slug)).collect())
}

/// Fetch + cache (weekly TTL, stale-served on failure), mirroring
/// [`crate::riven_catalogue::RivenCatalogue::load_cached`]. Returns the
/// `game_ref -> slug` map directly (rather than the raw
/// [`wf_data::riven_market::RivenWeapon`] list) since that's the only shape
/// any caller needs, and `RivenWeapon` itself isn't `Serialize`.
pub async fn load_cached(
    client: &reqwest::Client,
    platform: &str,
) -> anyhow::Result<HashMap<String, String>> {
    Ok(load_cached_with_origin(client, platform).await?.0)
}

/// [`load_cached`], also reporting whether the map came from the local cache
/// or a download (see [`wf_data::cache::load_or_fetch`]).
pub async fn load_cached_with_origin(
    client: &reqwest::Client,
    platform: &str,
) -> anyhow::Result<(HashMap<String, String>, wf_data::cache::Origin)> {
    let file = crate::market_file(platform, CACHE_FILE);
    let (map, origin) =
        wf_data::market_queue::load_catalogue::<HashMap<String, String>, _>(&file, crate::CATALOGUE_TTL, || fetch(client, platform)).await?;
    tracing::info!("riven market weapon slugs: {} ({} weapons)", origin.describe(), map.len());
    Ok((map, origin))
}

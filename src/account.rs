//! Finding and saving the player's account id, and reporting their mastery.

use anyhow::{Context, Result};
use wf_config::Config;
use wf_data::http_client;

use crate::catalogues::load_quantities;

/// Save a Warframe account id to the config for mastery lookup.
/// `wf-lite set-account <account-id>`.
pub(crate) fn set_account_cmd(config_path: &std::path::Path) -> Result<()> {
    let id = std::env::args()
        .nth(2)
        .context("usage: set-account <account-id> (from https://www.warframe.com/api/user-data)")?;
    let mut config = Config::load(config_path)?;
    config.account_id = Some(id.clone());
    config.save(config_path)?;
    println!("saved account_id={id} to {}", config_path.display());
    Ok(())
}

/// Auto-detect the local account id from `EE.log` and save it to config.
///
/// The id is scraped from the log (see `wf_log::scan_account`) and every
/// candidate is verified against the public profile API — only an id whose
/// `DisplayName` matches the logged-in name is accepted, so a squadmate's id can
/// never be saved by mistake.
///
/// The log only carries the id after certain activity (cracking a relic in a
/// squad, a Duviri race), so when it yields no verified id this falls back to
/// reading it from the running game's memory (`wf_mem::scan_account_id` — a
/// local read only, nothing is sent to DE's inventory endpoint). That id goes
/// through the same profile verification before it's saved.
pub(crate) async fn detect_account_cmd(config: &Config, config_path: &std::path::Path) -> Result<()> {
    let log_path = config.resolve_ee_log()?;
    println!("\n== Detect account id ==\n  scanning {}", log_path.display());
    let text = std::fs::read_to_string(&log_path)
        .with_context(|| format!("reading {}", log_path.display()))?;
    let scan = wf_log::scan_account(&text);

    let name = scan.local_name.clone().context(
        "no `Logged in <name>` line in EE.log — log in to Warframe once, then retry",
    )?;
    println!("  logged-in player: {name}");

    let client = http_client();
    for id in &scan.candidates {
        if account_is(&client, id, &name).await {
            return save_detected_account(config_path, id);
        }
    }
    let log_outcome = if scan.candidates.is_empty() {
        "no account id in EE.log yet".to_string()
    } else {
        format!("{} candidate id(s) in EE.log but none verified as {name}", scan.candidates.len())
    };

    #[cfg(feature = "mem-scan")]
    let log_outcome = {
        println!("  {log_outcome} — reading it from the running game's memory instead");
        let mem_outcome = match wf_mem::scan_account_id() {
            Ok(id) if account_is(&client, &id, &name).await => {
                return save_detected_account(config_path, &id);
            }
            Ok(id) => format!("the id in game memory ({id}) didn't verify as {name}"),
            Err(e) => format!("{e:#}"),
        };
        format!("{log_outcome}, and the memory fallback failed: {mem_outcome}")
    };

    anyhow::bail!(
        "{log_outcome}. The log only carries the id after certain activity (cracking a relic \
         in a squad, a Duviri race) — play a bit and retry, or set it manually with \
         `wf-lite set-account <id>`."
    )
}

/// Whether the public profile for `id` carries `name` as its `DisplayName` —
/// the check every `detect-account` candidate must pass before it's saved.
async fn account_is(client: &reqwest::Client, id: &str, name: &str) -> bool {
    match wf_relic::mastery::fetch_display_name(client, id).await {
        Ok(Some(profile_name)) if profile_name.eq_ignore_ascii_case(name) => {
            println!("  verified {id} → {profile_name}");
            true
        }
        Ok(Some(other)) => {
            tracing::debug!("candidate {id} is {other}, not {name}");
            false
        }
        Ok(None) => {
            tracing::debug!("candidate {id} has no profile");
            false
        }
        Err(e) => {
            tracing::warn!("verifying {id} failed: {e:#}");
            false
        }
    }
}

fn save_detected_account(config_path: &std::path::Path, id: &str) -> Result<()> {
    let mut cfg = Config::load(config_path)?;
    cfg.account_id = Some(id.to_string());
    cfg.save(config_path)?;
    println!("  saved account_id to {}", config_path.display());
    Ok(())
}

/// Fetch and report the player's mastered set. `wf-lite mastery [account_id]`
/// (uses the config's `account_id` if none is given).
pub(crate) async fn mastery_cmd(config: &Config) -> Result<()> {
    let account_id = std::env::args()
        .nth(2)
        .or_else(|| config.account_id.clone())
        .context(
            "no account id — pass one (`wf-lite mastery <id>`) or set `account_id` in the config.\n\
             Find it at https://www.warframe.com/api/user-data (the `user_id` value)",
        )?;

    println!("\n== Mastery ({account_id}) ==");
    let client = http_client();
    let mastery = wf_relic::mastery::fetch(&client, &account_id, &load_quantities(&client).await).await?;
    println!("  mastered items: {}", mastery.len());

    // Spot-check a few well-known primes.
    for name in [
        "Mirage Prime Blueprint",
        "Braton Prime Receiver",
        "Titania Prime Blueprint",
    ] {
        println!(
            "  {name:<28} {}",
            if mastery.is_mastered(name) { "MASTERED" } else { "not mastered" }
        );
    }
    Ok(())
}

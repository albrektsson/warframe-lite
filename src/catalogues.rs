//! The catalogues a command can do without, with what to use when one can't be loaded.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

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

pub(crate) type LiveMastery = watch::Receiver<Arc<wf_relic::MasterySet>>;

/// Both overlay scanners read the same snapshot, including changes saved by
/// Settings or a CLI command in another process.
pub(crate) fn live_mastery(
    config: &Config,
    client: reqwest::Client,
    quantities: Arc<wf_relic::PartQuantities>,
    initial: wf_relic::MasterySet,
) -> LiveMastery {
    let (updates, mastery) = watch::channel(Arc::new(initial));
    let (account, changes) = watch::channel(config.account_id.clone());
    tokio::spawn(async move {
        let Ok(path) = Config::default_path() else { return };
        let follow = wf_relic::mastery::follow(&client, &quantities, changes, |_, set| {
            updates.send_if_modified(|current| {
                if **current == set {
                    return false;
                }
                tracing::info!("overlay mastery: {}", set.summary());
                *current = Arc::new(set);
                true
            });
        });
        tokio::select! {
            _ = updates.closed() => {}
            _ = follow => {}
            _ = watch_account(&path, account) => {}
        }
    });
    mastery
}

async fn watch_account(path: &std::path::Path, account: watch::Sender<Option<String>>) {
    use std::os::unix::fs::MetadataExt;

    let mut previous = None;
    loop {
        let modified = std::fs::metadata(path).map(|m| (m.ino(), m.modified().ok())).ok();
        if previous != Some(modified) {
            if let Ok(config) = Config::load(path) {
                config.recommendations.apply();
                account.send_if_modified(|id| {
                    if *id == config.account_id {
                        return false;
                    }
                    *id = config.account_id;
                    true
                });
                previous = Some(modified);
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn account_changes_include_removal_and_ignore_invalid_or_unrelated_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut config = Config { account_id: Some("first".into()), ..Config::default() };
        config.save(&path).unwrap();
        let (tx, mut ids) = watch::channel(None);
        let check = async {
            ids.changed().await.unwrap();
            assert_eq!(ids.borrow().as_deref(), Some("first"));
            config.overlay.fissures = !config.overlay.fissures;
            config.save(&path).unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(!ids.has_changed().unwrap());
            std::fs::write(&path, "account_id = [").unwrap();
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(!ids.has_changed().unwrap());
            config.account_id = Some("second".into());
            config.save(&path).unwrap();
            ids.changed().await.unwrap();
            assert_eq!(ids.borrow().as_deref(), Some("second"));
            std::fs::remove_file(&path).unwrap();
            ids.changed().await.unwrap();
            assert!(ids.borrow().is_none());
        };
        tokio::select! {
            _ = watch_account(&path, tx) => panic!("watcher stopped"),
            result = tokio::time::timeout(Duration::from_secs(10), check) => result.unwrap(),
        }
    }
}

use crate::{egui, BrowseApp};
use std::time::{Duration, Instant};
use wf_data::market_queue::{self, Mode, Stats};

#[derive(Clone)]
struct Snapshot {
    at: Instant,
    stats: Result<Stats, String>,
    prices: usize,
    rivens: usize,
}

impl Snapshot {
    fn read(platform: &str) -> Self {
        Self {
            at: Instant::now(),
            stats: market_queue::stats().map_err(|e| e.to_string()),
            prices: wf_relic::price_cache(platform).len(),
            rivens: wf_relic::riven_price_cache(platform).len(),
        }
    }
}

pub(super) fn show(app: &mut BrowseApp, ui: &mut egui::Ui) {
    let before = app.config.market_mode;
    ui.horizontal_wrapped(|ui| {
        for (label, mode) in [
            ("Standard", Mode::Standard),
            ("Conservative", Mode::Conservative),
            ("Offline", Mode::Offline),
        ] {
            ui.selectable_value(&mut app.config.market_mode, mode, label);
        }
    });
    if app.config.market_mode != before {
        if let Err(e) = app.config.save(&app.config_path) {
            app.config.market_mode = before;
            app.settings_status = format!("Save failed: {e:#}");
        } else {
            app.settings_status = "Saved market settings".to_string();
        }
    }
    ui.weak(match app.config.market_mode {
        Mode::Standard=>"Up to 2 requests/s and 8 Riven searches/min. Limited background prewarming.",
        Mode::Conservative=>"Up to 1 request/s and 4 Riven searches/min. No prewarming.",
        Mode::Offline=>"Only saved market prices and catalogues. Other services such as fissures still connect.",
    });
    let id = ui.scope_id().with("market-api");
    let interval = Duration::from_secs(3);
    let mut snapshot = ui.data(|data| data.get_temp::<Snapshot>(id));
    if snapshot.as_ref().is_none_or(|s| s.at.elapsed() >= interval) {
        let next = Snapshot::read(&app.market_platform);
        ui.data_mut(|data| data.insert_temp(id, next.clone()));
        snapshot = Some(next);
    }
    ui.ctx().request_repaint_after(interval);
    let Some(snapshot) = snapshot else { return };
    ui.label(format!(
        "{} • {} cached prices • {} Riven valuations",
        app.market_platform, snapshot.prices, snapshot.rivens
    ));
    let stats = match snapshot.stats {
        Ok(stats) => stats,
        Err(e) => {
            ui.label(format!("Market diagnostics unavailable • {e}"));
            return;
        }
    };
    if stats.blocked {
        ui.label("Market access suspended after HTTP 403. Resume only when access is restored.");
        if ui.button("Resume market access").clicked() {
            if let Err(e) = market_queue::resume_after_forbidden() {
                app.settings_status = format!("Resume failed: {e:#}");
            }
            ui.data_mut(|data| data.remove::<Snapshot>(id));
        }
    } else if stats.paused_secs > 0 {
        ui.label(format!(
            "Market requests paused for {} s",
            stats.paused_secs
        ));
    } else if stats.reduced {
        ui.label("Reduced to one connection after HTTP 509");
    }
    ui.label(format!(
        "All processes • {} requests total • {} in the last minute • {} rate limits",
        stats.total, stats.last_minute, stats.limited
    ));
    if stats.status != 0 {
        ui.label(format!("Last response • HTTP {}", stats.status));
    }
    let ratio = 100.0 * stats.hits as f64 / (stats.hits + stats.sent).max(1) as f64;
    ui.label(format!("This browser session • {} requests • {} queued • {} cache hits ({ratio:.1}%) • {} reused from disk while refreshing",stats.sent,stats.pending,stats.hits,stats.shared));
}

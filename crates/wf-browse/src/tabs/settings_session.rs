use crate::egui;
use std::time::{Duration, Instant};
use wf_data::{cache, config::control, session::Session};

pub(super) fn show(ui: &mut egui::Ui) {
    let id = ui.scope_id().with("overlay-session");
    let interval = Duration::from_secs(2);
    let (_, running, session) = ui.data_mut(|data| {
        let snapshot = data.get_temp_mut_or_insert_with(id, || {
            (
                Instant::now(),
                control::overlay_running(),
                Session::latest().map(std::sync::Arc::new),
            )
        });
        if snapshot.0.elapsed() >= interval {
            *snapshot = (
                Instant::now(),
                control::overlay_running(),
                Session::latest().map(std::sync::Arc::new),
            );
        }
        snapshot.clone()
    });
    ui.ctx().request_repaint_after(interval);
    ui.label(if running {
        "Overlay connected"
    } else {
        "Overlay control socket unavailable"
    });
    let Some(session) = session else {
        ui.weak("No overlay session recorded.");
        return;
    };
    let age = |at| cache::format_age(Duration::from_secs(cache::now_unix().saturating_sub(at)));
    ui.label(format!(
        "Latest session started {} ago • Scanner: {}",
        age(session.started),
        session.scanner
    ));
    if let Some((w, h)) = session.window {
        ui.label(format!("Game window {w} × {h}"));
    } else {
        ui.weak("No game window detected yet.");
    }
    if let Some(ms) = session.startup_ms {
        let status = if session.world_online == Some(true) {
            "online"
        } else {
            "unavailable"
        };
        ui.label(format!(
            "Initial data load {ms} ms • Last fissure refresh {status}"
        ));
    }
    ui.label(format!(
        "{} screens observed • {} of {} cards priced",
        session.screens, session.priced, session.cards
    ));
    ui.weak("Recent suggestions only. Your selections are unknown. Timings start at detection.");
    for screen in &session.recent {
        ui.separator();
        ui.label(format!(
            "{} ago • First update {} ms • Settled {} ms",
            age(screen.at),
            screen.first_ms,
            screen.settled_ms
        ));
        for (name, price) in &screen.cards {
            let price = price.map_or_else(|| "—".into(), |p| format!("{p}p"));
            let suggested = if screen.suggested.as_ref() == Some(name) {
                " • suggested"
            } else {
                ""
            };
            ui.label(format!("{name}   {price}{suggested}"));
        }
    }
}

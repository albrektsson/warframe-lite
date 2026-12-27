//! `wf-lite overlay`: the live overlay, the commands that control it, and `overlay-png`.

use std::time::Duration;

use anyhow::{Context, Result};
use wf_data::config::{Config, control};
use wf_data::config::control::{ClaimError, Command};
use wf_data::{http_client, worldstate};
use wf_data::poll::backoff_interval;

use crate::demo::build_demo_panels;
use crate::game_log::follow_game_log;
use crate::ocr;
use crate::screen::{Screen, SharedScreen};

/// Fixed overlay surface size. Both the world-state and reward panels are
/// embedded top-left into this; the unused remainder is transparent and
/// click-through, so a single fixed-size layer surface can show either panel.
const OVERLAY_W: u32 = wf_overlay::render::WIDTH;

const OVERLAY_H: u32 = 340;

/// How long the overlay polls for the game window before falling back to the
/// compositor's default output (lets it be launched together with the game).
const WINDOW_WAIT: Duration = Duration::from_secs(30);

/// Ceiling on the worldstate-refresh backoff (see [`wf_data::poll::backoff_interval`])
/// — long enough to stop hammering a struggling server, short enough
/// that fissures come back within a reasonable window once it recovers.
const WORLDSTATE_RETRY_CAP: Duration = Duration::from_secs(600);

/// How much jitter (as a fraction of the interval) to apply to worldstate
/// refresh timing, so relaunch clustering and update-triggered cache
/// invalidation across independent installs don't line up into synchronized
/// bursts against DE's server (issue #100).
const WORLDSTATE_JITTER: f64 = 0.2;

/// Ceiling on the one-time random delay before the overlay's first network
/// call (issue #100) — see [`wf_data::poll::startup_delay`].
const STARTUP_JITTER_MAX: Duration = Duration::from_secs(3);

/// Show the live overlay as a `wlr-layer-shell` surface: live Fissures normally,
/// automatically swapping to the relic reward result for a few seconds when a
/// fissure reward is detected in the log.
pub(crate) async fn run_overlay(config: Config) -> Result<()> {
    use std::sync::mpsc;

    let claim = match control::claim() {
        Ok(claim) => Some(claim),
        Err(ClaimError::AlreadyRunning) => {
            anyhow::bail!("an overlay is already running (wf-lite show|hide|toggle controls it)")
        }
        Err(ClaimError::Unavailable(e)) => {
            tracing::warn!("overlay control socket unavailable ({e:#}); toggle disabled");
            None
        }
    };

    wf_data::session::Session::start();
    let font = wf_overlay::load_font()?;
    let client = http_client();
    let refresh = Duration::from_secs(config.fissure_refresh_secs.max(15));
    let screen = SharedScreen::new(Screen::new((&config.overlay).into()));

    match config.resolve_ee_log() {
        Ok(ee_log) => {
            screen.lock().follow_log();
            tokio::spawn(follow_game_log(ee_log, screen.clone()));
        }
        Err(e) => {
            tracing::warn!(
                "could not resolve EE.log path ({e:#}) — fissures panel will not be gated by login/mission state"
            );
        }
    }

    println!("\n== Live overlay (Ctrl-C to stop) ==");
    println!(
        "  placement: {} (margin {:.0}%x{:.0}%); fissure panel: {}; opacity: {}",
        config.overlay.anchor,
        config.overlay.margin_x.clamp(0.0, 1.0) * 100.0,
        config.overlay.margin_y.clamp(0.0, 1.0) * 100.0,
        if config.overlay.fissures { "on" } else { "reward-only" },
        config.overlay.opacity,
    );
    // A small random delay before the very first network call (issue #100):
    // many independent installs launching around the same real-world moment
    // (a patch drop, a scheduled restart) would otherwise all fire their
    // first request in the same instant; negligible next to the window
    // placement wait further below (`WINDOW_WAIT`, up to 30s).
    tokio::time::sleep(wf_data::poll::startup_delay(STARTUP_JITTER_MAX)).await;

    // A failed initial fetch (DE's server down/erroring right at launch —
    // see issue #40) must never take the overlay down with it: start with an
    // empty world-state and let the refresh loop below fill it in once the API
    // recovers, backing off its retry cadence the same way it would for any
    // later failure (`consecutive_failures` seeds at 1 here, not 0).
    let mut consecutive_failures: u32 = 0;
    let loading = std::time::Instant::now();
    let (initial_world, prewarm_ctx) = tokio::join!(
        worldstate::fetch(&client),
        ocr::start_relic_watch(&config, &client, screen.clone()),
    );
    wf_data::session::Session::update(|s| {
        s.startup_ms = Some(loading.elapsed().as_millis() as u64);
        s.world_online = Some(initial_world.is_ok());
    });
    match initial_world {
        Ok(ws) => screen.lock().set_world(Some(ws)),
        Err(e) => {
            tracing::warn!("initial worldstate fetch failed: {e:#} — starting with empty fissures");
            consecutive_failures = 1;
            screen.lock().set_world(None);
        }
    }
    let size = (OVERLAY_W, OVERLAY_H);
    let initial = screen.lock().render(std::time::Instant::now(), &font, size);

    let (tx, rx) = mpsc::channel();
    let (placement_tx, placement_rx): (
        mpsc::Sender<wf_overlay::layer::PlacementUpdate>,
        mpsc::Receiver<wf_overlay::layer::PlacementUpdate>,
    ) = mpsc::channel();

    // Control socket: lets a KDE global shortcut or a running settings tab act
    // on this overlay without a restart.
    if let Some(claim) = claim {
        spawn_control_listener(claim, screen.clone(), placement_tx.clone(), config.clone(), client.clone())?;
    }

    // World state: also drives fissure-start price pre-warming off this same
    // refresh (see `prewarm_ctx`) rather than polling it a second time.
    {
        let client = client.clone();
        let screen = screen.clone();
        tokio::spawn(async move {
            let mut last_fetch = tokio::time::Instant::now();
            // Tiers a pre-warm has already been dispatched for this session —
            // re-checked against `active` below so a tier that goes quiet and
            // later starts again (a fresh fissure of the same era) re-triggers
            // pre-warming instead of being skipped forever.
            let mut warmed_tiers: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut consecutive_failures = consecutive_failures;
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let interval = wf_data::poll::jitter(
                    backoff_interval(refresh, consecutive_failures, WORLDSTATE_RETRY_CAP),
                    WORLDSTATE_JITTER,
                );
                if last_fetch.elapsed() >= interval {
                    let result = worldstate::fetch(&client).await;
                    wf_data::session::Session::update(|s| s.world_online = Some(result.is_ok()));
                    match result {
                        Ok(fresh) => {
                            consecutive_failures = 0;
                            if let Some(ctx) = &prewarm_ctx {
                                let active = fresh.active_fissure_tiers();
                                warmed_tiers.retain(|t| active.contains(t));
                                let new_tiers: std::collections::HashSet<String> =
                                    active.difference(&warmed_tiers).cloned().collect();
                                if !new_tiers.is_empty() {
                                    warmed_tiers.extend(new_tiers.iter().cloned());
                                    tokio::spawn(ocr::prewarm_new_tiers(ctx.clone(), new_tiers));
                                }
                            }
                            screen.lock().set_world(Some(fresh));
                        }
                        Err(e) => {
                            screen.lock().set_world(None);
                            consecutive_failures += 1;
                            let next = backoff_interval(refresh, consecutive_failures, WORLDSTATE_RETRY_CAP);
                            tracing::warn!(
                                "worldstate refresh failed: {e:#} — backing off to {}s",
                                next.as_secs()
                            );
                        }
                    }
                    last_fetch = tokio::time::Instant::now();
                }
            }
        });
    }

    // Renderer: rebuild the frame each second (ETAs tick, reward panel expires,
    // visibility may have toggled), or at once for a reward, and push it to the
    // layer surface. On its own, so a slow download never holds up a reward.
    {
        let screen = screen.clone();
        tokio::spawn(async move {
            loop {
                let _ = tokio::time::timeout(Duration::from_secs(1), screen.urgent()).await;
                let frame = screen.lock().render(std::time::Instant::now(), &font, size);
                if tx.send(frame).is_err() {
                    break; // overlay closed
                }
            }
        });
    }

    // Place the overlay on the game's monitor, hugging its window corner. Poll
    // briefly for the window so the overlay can be started *with* the game (e.g.
    // from Steam launch options) before Xwayland has mapped it.
    let window = wait_for_window(WINDOW_WAIT).await;
    match window {
        Some((x, y, w, h)) => println!("  overlay target: game window {w}x{h} at ({x},{y})"),
        None => println!("  overlay target: compositor default (game window not found)"),
    }

    let placement = wf_overlay::layer::Placement::parse(
        &config.overlay.anchor,
        config.overlay.margin_x,
        config.overlay.margin_y,
    );

    spawn_window_tracker(window, screen, placement_tx);

    // The Wayland event loop is blocking and uses non-Send types; run it on a
    // dedicated blocking thread.
    tokio::task::spawn_blocking(move || {
        wf_overlay::layer::run(initial, rx, placement, placement_rx, window)
    })
    .await
    .context("overlay thread panicked")?
}

/// How often [`spawn_window_tracker`] re-reads the game window's rectangle.
const WINDOW_TRACK_INTERVAL: Duration = Duration::from_secs(2);

/// Keep the overlay hugging the game window after startup. The rectangle
/// [`wait_for_window`] returns is only a snapshot: the overlay starts early, often
/// while the game is still on its loading-sized window, before it goes
/// fullscreen, or before it has a window at all (then the overlay falls back to
/// the compositor's default monitor). Left alone, a restart would place the panel
/// against that stale rectangle rather than where the saved anchor/margins say.
/// This polls the window's rectangle and, whenever it changes, re-sends the
/// current live placement together with the new rectangle. A missing window
/// (game closed or not up yet) sends nothing, so the panel stays where it was.
fn spawn_window_tracker(
    initial: Option<wf_overlay::layer::WindowRect>,
    screen: SharedScreen,
    placement_tx: std::sync::mpsc::Sender<wf_overlay::layer::PlacementUpdate>,
) {
    tokio::spawn(async move {
        let record_size = |window: Option<wf_overlay::layer::WindowRect>| {
            wf_data::session::Session::update(|s| s.window = window.map(|(_, _, w, h)| (w, h)));
        };
        record_size(initial);
        let mut last = initial;
        loop {
            tokio::time::sleep(WINDOW_TRACK_INTERVAL).await;
            let current = tokio::task::spawn_blocking(|| crate::capture::warframe_geometry().ok())
                .await
                .ok()
                .flatten();
            if current == last {
                continue;
            }
            if current.map(|(_, _, w, h)| (w, h)) != last.map(|(_, _, w, h)| (w, h)) {
                record_size(current);
            }
            if current.is_none() {
                last = None;
                continue;
            }
            tracing::info!("game window changed from {last:?} to {current:?}; re-placing overlay");
            last = current;
            let placement = placement_of(screen.lock().settings());
            if placement_tx.send((placement, current)).is_err() {
                break; // overlay closed
            }
        }
    });
}

fn placement_of(s: &wf_data::config::control::LiveOverlaySettings) -> wf_overlay::layer::Placement {
    wf_overlay::layer::Placement::parse(&s.anchor, s.margin_x, s.margin_y)
}

/// Act on each [`Command`] sent to this overlay: on `screen`, re-anchoring the
/// layer surface via `placement_tx` for new settings. Demo panels are fetched on
/// their own task, since that hits the network. Holds `claim` for the life of
/// the overlay.
fn spawn_control_listener(
    claim: control::Claim,
    screen: SharedScreen,
    placement_tx: std::sync::mpsc::Sender<wf_overlay::layer::PlacementUpdate>,
    config: Config,
    client: reqwest::Client,
) -> Result<()> {
    use std::time::Instant;
    use tokio::io::AsyncReadExt;

    let control::Claim { listener, .. } = &claim;
    listener.set_nonblocking(true)?;
    let listener = tokio::net::UnixListener::from_std(listener.try_clone()?)?;
    println!("  control:   wf-lite toggle|show|hide|copy");
    tokio::spawn(async move {
        let _claim = claim;
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            let mut buf = String::new();
            if stream.read_to_string(&mut buf).await.is_err() {
                continue;
            }
            // Someone only checking whether an overlay is up says nothing.
            if buf.is_empty() {
                continue;
            }
            let Some(command) = Command::parse(&buf) else {
                tracing::warn!("unknown overlay control command {buf:?}");
                continue;
            };
            match command {
                Command::Toggle => {
                    let shown = screen.lock().toggle();
                    tracing::info!("overlay {}", if shown { "shown" } else { "hidden" });
                }
                Command::Show => screen.lock().set_visible(true),
                Command::Hide => screen.lock().set_visible(false),
                Command::Copy => {
                    let rows = screen.lock().reward(Instant::now()).map(<[_]>::to_vec);
                    copy_best_reward(rows);
                }
                Command::DemoOn => {
                    if !screen.lock().demo_on(Instant::now()) {
                        continue;
                    }
                    let (screen, config, client) = (screen.clone(), config.clone(), client.clone());
                    tokio::spawn(async move {
                        let panels = build_demo_panels(&config, &client)
                            .await
                            .inspect_err(|e| tracing::warn!("demo mode: building its panels failed: {e:#}"))
                            .ok();
                        screen.lock().demo_ready(Instant::now(), panels);
                    });
                }
                Command::DemoOff => {
                    screen.lock().demo_off();
                    tracing::info!("demo mode off");
                }
                Command::ApplySettings(p) => {
                    let placement = placement_of(&p);
                    // Re-query the game window rather than reusing the
                    // one captured at overlay startup: the overlay is
                    // deliberately started early, often while the game
                    // is still on a loading/menu-sized window, so that
                    // startup snapshot can be stale by the time a
                    // settings UI pushes a live placement — margins
                    // recomputed against it then land far from where
                    // the same anchor/margin values would land against
                    // the game's actual current window.
                    let window = crate::capture::warframe_geometry().ok();
                    let _ = placement_tx.send((placement, window));
                    tracing::info!("applied live overlay settings: {p:?}");
                    screen.lock().apply_settings(p);
                }
                Command::Quit => {
                    tracing::info!("asked to quit");
                    std::process::exit(0);
                }
            }
        }
    });
    Ok(())
}

/// Env var to override the `wl-copy` binary path, for users with a
/// differently-named/pathed clipboard binary.
fn wl_copy_bin() -> String {
    std::env::var("WF_WL_COPY").unwrap_or_else(|_| "wl-copy".into())
}

/// Format a reward row as clipboard-ready text for Warframe's trade chat, e.g.
/// `"Mirage Prime Systems 45p"`. Falls back to just the name when the price is
/// unresolved (shown as "—" in the overlay).
fn clipboard_text(row: &wf_overlay::RewardRow) -> String {
    match row.plat {
        Some(p) => format!("{} {p}p", row.name),
        None => row.name.clone(),
    }
}

/// Handle the `copy` control-socket command: find the current best-pick reward
/// row among the rewards currently on screen
/// and copy it to the clipboard. Logs a clear message — never crashes or
/// hangs — if there's no active reward or `wl-copy` isn't available.
fn copy_best_reward(rows: Option<Vec<wf_overlay::RewardRow>>) {
    let Some(rows) = rows else {
        tracing::warn!("copy requested but no active reward to copy");
        return;
    };
    let Some(best) = rows.iter().find(|r| r.best_pick) else {
        tracing::warn!("copy requested but no best-pick reward row");
        return;
    };
    let text = clipboard_text(best);
    match copy_to_clipboard(&text) {
        Ok(()) => tracing::info!("copied to clipboard: {text}"),
        Err(e) => tracing::warn!("clipboard copy failed ({e:#}); is wl-copy installed?"),
    }
}

/// Shell out to `wl-copy` (or `$WF_WL_COPY`) with `text` on stdin. Not
/// practically unit-testable (external process, real Wayland compositor) —
/// rely on manual verification instead.
fn copy_to_clipboard(text: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new(wl_copy_bin())
        .stdin(Stdio::piped())
        .spawn()
        .context("spawning wl-copy")?;
    child
        .stdin
        .take()
        .context("wl-copy stdin unavailable")?
        .write_all(text.as_bytes())
        .context("writing to wl-copy stdin")?;
    let status = child.wait().context("waiting for wl-copy")?;
    anyhow::ensure!(status.success(), "wl-copy exited with {status}");
    Ok(())
}

/// Client side of the control socket: send a single command to a running overlay.
pub(crate) fn overlay_control(cmd: &str) -> Result<()> {
    control::send(&Command::parse(cmd).with_context(|| format!("unknown overlay command {cmd:?}"))?)?;
    println!("sent '{cmd}' to the overlay");
    Ok(())
}

/// Poll for the Warframe window up to `timeout`, returning its root-space
/// rectangle once found (or `None` if it never appears).
async fn wait_for_window(timeout: Duration) -> Option<(i32, i32, u32, u32)> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(rect) = crate::capture::warframe_geometry() {
            return Some(rect);
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Render the live world-state panel offscreen to a PNG (for visual verification
/// of the overlay renderer without needing the on-screen layer surface).
pub(crate) async fn overlay_png(config: &Config, out: Option<String>) -> Result<()> {
    let out = out.unwrap_or_else(|| "overlay.png".to_string());
    println!("\n== Rendering overlay panel ==");
    let ws = worldstate::fetch(&http_client()).await?;
    let font = wf_overlay::load_font()?;
    let canvas = wf_overlay::render_panel(&ws, &font, &config.overlay.fissure_filter, false);
    let img = image::RgbaImage::from_raw(canvas.width, canvas.height, canvas.buf)
        .context("canvas buffer -> image")?;
    img.save(&out).map_err(|e| anyhow::anyhow!("saving {out}: {e}"))?;
    println!("  {}x{} panel saved to {out}", img.width(), img.height());
    Ok(())
}

#[cfg(test)]
mod clipboard_tests {
    use super::clipboard_text;
    use wf_overlay::RewardRow;

    fn row(name: &str, plat: Option<u32>) -> RewardRow {
        RewardRow {
            name: name.into(),
            plat,
            best_pick: true,
            mastered: false,
            owned_count: None,
            vaulted: false,
            wishlisted: false,
        }
    }

    #[test]
    fn formats_name_and_plat() {
        assert_eq!(
            clipboard_text(&row("Mirage Prime Systems", Some(45))),
            "Mirage Prime Systems 45p"
        );
    }

    #[test]
    fn falls_back_to_name_when_plat_unresolved() {
        assert_eq!(clipboard_text(&row("Volnus Prime Blueprint", None)), "Volnus Prime Blueprint");
    }
}

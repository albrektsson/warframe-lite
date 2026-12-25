//! `wf-tray` — the system-tray subsystem of warframe-lite.
//!
//! Sits in the KDE tray (a DBus StatusNotifierItem via [`ksni`], pure-Rust so
//! no libdbus dependency) and waits for Warframe to start. When the game
//! window appears it auto-starts the overlay (`<this binary> overlay`); when
//! the game closes it stops it again. The tray menu also shows/hides the
//! overlay, opens the settings window, opens the mastery/relic browser,
//! detects the account id, and quits — a single control point for the app's
//! modes.
//!
//! [`run`] is the entry point both the standalone `wf-tray` binary (kept for
//! dev/embedding) and the merged `wf-lite` binary call — `wf-lite`'s bare
//! invocation and its `tray` subcommand both run this in-process, on the
//! same tokio runtime, rather than spawning a separate tray process (see
//! ticket #69). It supervises the overlay (and the settings/browse windows
//! opened from its menu) as separate *child processes* rather than embedding
//! them, so a GUI crash can't take the tray or the overlay down with it, and
//! the overlay can be started/stopped independently as the game
//! appears/disappears.
//!
//! It does not initialize a `tracing` subscriber itself — the process that
//! owns `main` (the standalone `wf-tray` binary, or `wf-lite`) does that
//! once, since a second `tracing_subscriber::fmt()...init()` call in the
//! same process would panic.

use std::path::PathBuf;
use std::process::Child;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ksni::TrayMethods;
use tokio::signal::unix::{signal, SignalKind};
use wf_config::control::{self, Command};

const POLL: Duration = Duration::from_secs(2);
/// Consecutive failed presence polls required before treating the game as
/// actually gone (see [`WfTray::on_game_state`]'s docs) — at [`POLL`]'s
/// cadence, ~6 seconds of sustained absence.
const ABSENCE_DEBOUNCE: u32 = 3;

/// Whether the game is up, judged from repeated window polls: one hit is
/// believed at once, but only [`ABSENCE_DEBOUNCE`] misses in a row mean it's
/// gone (see [`WfTray::on_game_state`]).
#[derive(Default)]
struct GamePresence {
    present: bool,
    /// Misses in a row.
    misses: u32,
}

impl GamePresence {
    /// Take one poll's result; returns whether the game has just exited.
    fn observe(&mut self, seen: bool) -> bool {
        self.misses = if seen { 0 } else { self.misses.saturating_add(1) };
        let was_present = self.present;
        self.present = seen || (was_present && self.misses < ABSENCE_DEBOUNCE);
        was_present && !self.present
    }
}

/// How much of a failed scan's error message `status_text` shows in the
/// tooltip/menu status line — long enough to be useful (the setcap-hint
/// command itself is well under this), short enough not to blow out the
/// tray's tooltip width.
const SCAN_STATUS_MAX_LEN: usize = 160;

/// The warframe-lite mark (a hexagon enclosing an "M"), bundled as a PNG so the
/// tray icon lives inside the binary — no dependency on an installed icon theme,
/// which is why a bare `icon_name` showed nothing. Decoded once into ksni's
/// ARGB32 pixmap on first use.
fn app_icon() -> Vec<ksni::Icon> {
    static ICON: OnceLock<Option<ksni::Icon>> = OnceLock::new();
    ICON.get_or_init(|| {
        let bytes = include_bytes!("../assets/icon.png");
        match image::load_from_memory(bytes) {
            Ok(img) => {
                let img = img.to_rgba8();
                let (width, height) = (img.width() as i32, img.height() as i32);
                let mut data = img.into_vec();
                // ksni wants ARGB32 in network byte order; `image` gives RGBA.
                for px in data.as_chunks_mut::<4>().0 {
                    px.rotate_right(1);
                }
                Some(ksni::Icon { width, height, data })
            }
            Err(e) => {
                tracing::error!("failed to decode bundled tray icon: {e}");
                None
            }
        }
    })
    .clone()
    .into_iter()
    .collect()
}

/// Register the tray icon and poll for the game window, driving auto
/// start/stop of the overlay through the tray state. Runs until the tray is
/// shut down (e.g. the DBus host disappears) or the process exits via the
/// menu's Quit item.
pub async fn run() -> anyhow::Result<()> {
    let tray = WfTray {
        auto_start: true,
        game: GamePresence::default(),
        overlay: None,
        overlay_visible: true,
        scan_status: Arc::new(Mutex::new(None)),
    };
    let handle = tray
        .spawn()
        .await
        .map_err(|e| anyhow::anyhow!("registering tray icon (is a StatusNotifier host running?): {e}"))?;
    tracing::info!("warframe-lite tray running; waiting for the game");

    // The menu's "Quit" item is the only place that stops it on the way out
    // (see its `activate` handler below) — but plenty of ways to end this
    // process skip that click entirely: `kill`/`pkill`, session logout, the
    // desktop launcher's own "stop app" action. Without a signal handler
    // those all leave the supervised `overlay` child (a plain
    // `Command::spawn()`, not double-forked) orphaned to run forever. Catch
    // SIGTERM/SIGINT here so any of those still stop it before we exit.
    // `spawn_self`'s `PR_SET_PDEATHSIG` covers the remaining case this can't
    // (SIGKILL, or a hard crash) by having the kernel signal the child
    // directly.
    {
        let handle = handle.clone();
        tokio::spawn(async move {
            let mut sigterm = match signal(SignalKind::terminate()) {
                Ok(s) => s,
                Err(e) => {
                    tracing::error!("failed to install SIGTERM handler: {e}");
                    return;
                }
            };
            let mut sigint = match signal(SignalKind::interrupt()) {
                Ok(s) => s,
                Err(e) => {
                    tracing::error!("failed to install SIGINT handler: {e}");
                    return;
                }
            };
            tokio::select! {
                _ = sigterm.recv() => {}
                _ = sigint.recv() => {}
            }
            tracing::info!("received termination signal; stopping overlay before exit");
            handle.update(|t: &mut WfTray| t.stop_own_overlay()).await;
            std::process::exit(0);
        });
    }

    // Poll for the game window and drive auto start/stop through the tray state.
    loop {
        tokio::time::sleep(POLL).await;
        let present = tokio::task::spawn_blocking(|| wf_capture::warframe_geometry().is_ok())
            .await
            .unwrap_or(false);
        if handle.update(move |t: &mut WfTray| t.on_game_state(present)).await.is_none() {
            break; // tray shut down
        }
    }
    Ok(())
}

struct WfTray {
    /// Auto-start the overlay when the game appears (and stop it when it exits).
    auto_start: bool,
    game: GamePresence,
    /// The overlay this tray started, if it is still running. Another one may
    /// be up instead — started by the browse window's placement preview or by
    /// hand — see [`WfTray::running`].
    overlay: Option<Child>,
    /// Our intended overlay visibility (what the last show/hide asked for).
    overlay_visible: bool,
    /// The last `Scan Memory` outcome (#72), `None` until the first click.
    /// `Arc<Mutex<>>` so it can be cloned into the detached reaping thread
    /// [`run_scan`] runs on while the live `WfTray` instance (which `ksni`
    /// owns/mutates via its own internal synchronization) still sees updates
    /// through the same underlying `Mutex` — `menu()`/`tool_tip()`/
    /// `status_text()` are rebuilt fresh from `&self` each time the tray is
    /// queried, so reading this at render time is sufficient; no need to
    /// touch `ksni`'s `Handle`/`update` async mechanism `run()`'s polling
    /// loop uses.
    scan_status: Arc<Mutex<Option<Result<(), String>>>>,
}

impl WfTray {
    /// Whether an overlay is up, whoever started it.
    fn running(&self) -> bool {
        self.overlay.is_some() || control::overlay_running()
    }

    fn status_text(&self) -> String {
        let mut text = if self.running() {
            if self.overlay_visible {
                "Overlay running".to_string()
            } else {
                "Overlay running (hidden)".to_string()
            }
        } else if self.game.present {
            "Warframe detected — overlay stopped".to_string()
        } else {
            "Waiting for Warframe…".to_string()
        };
        if let Some(scan) = self.scan_status.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            match scan {
                Ok(()) => text.push_str(" — last scan: ok"),
                Err(e) => {
                    text.push_str(" — last scan failed: ");
                    text.push_str(&truncate(e, SCAN_STATUS_MAX_LEN));
                }
            }
        }
        text
    }

    fn start_overlay(&mut self) {
        if self.running() {
            return;
        }
        match spawn_self(&["overlay"]) {
            Ok(child) => {
                self.overlay = Some(child);
                self.overlay_visible = true;
                tracing::info!("overlay started");
            }
            Err(e) => tracing::error!("could not start overlay: {e}"),
        }
    }

    /// Stop the overlay this tray started, if any; returns whether there was one.
    fn stop_own_overlay(&mut self) -> bool {
        let Some(mut child) = self.overlay.take() else { return false };
        let _ = child.kill();
        let _ = child.wait();
        tracing::info!("overlay stopped");
        true
    }

    /// Stop the overlay, whoever started it.
    fn stop_overlay(&mut self) {
        if !self.stop_own_overlay() && control::overlay_running() {
            match control::send(&Command::Quit) {
                Ok(()) => tracing::info!("asked the running overlay to quit"),
                Err(e) => tracing::error!("could not stop the overlay: {e:#}"),
            }
        }
    }

    /// React to the game's presence: reap a self-exited overlay, then auto start
    /// when the game is up (and stop when it's gone).
    ///
    /// "Gone" is debounced over [`ABSENCE_DEBOUNCE`] consecutive failed polls,
    /// not acted on from a single miss: [`wf_capture::warframe_geometry`]
    /// locates the game by matching its window title, which can transiently
    /// fail to find a window during a mission-end transition (the `EndOfMatch`
    /// results screen, the loading-screen cinematic back to the hub) without
    /// the game actually having exited. Reacting to a single miss killed and
    /// respawned the overlay on essentially every mission end — losing its
    /// in-memory placement/opacity/fissure-filter overrides pushed live over
    /// the control socket (a fresh process only has whatever's on disk) and
    /// presenting as the panel randomly "resetting" position mid-session.
    fn on_game_state(&mut self, present: bool) {
        let exited = self.game.observe(present);
        if let Some(child) = &mut self.overlay {
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.overlay = None;
            }
        }
        if present {
            if self.auto_start {
                self.start_overlay();
            }
        } else if exited {
            // Only when the game exits: an overlay started without the game is
            // someone previewing it.
            self.stop_overlay();
        }
    }
}

impl ksni::Tray for WfTray {
    fn id(&self) -> String {
        "warframe-lite".into()
    }
    fn title(&self) -> String {
        "warframe-lite".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        app_icon()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "warframe-lite".into(),
            description: self.status_text(),
            icon_name: String::new(),
            icon_pixmap: app_icon(),
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: self.status_text(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
        ];

        if self.running() {
            items.push(
                CheckmarkItem {
                    label: "Overlay shown".into(),
                    checked: self.overlay_visible,
                    activate: Box::new(|this: &mut Self, _| {
                        this.overlay_visible = !this.overlay_visible;
                        let command = if this.overlay_visible { Command::Show } else { Command::Hide };
                        if let Err(e) = control::send(&command) {
                            tracing::error!("could not show/hide the overlay: {e:#}");
                        }
                    }),
                    ..Default::default()
                }
                .into(),
            );
            items.push(
                StandardItem {
                    label: "Stop overlay".into(),
                    icon_name: "media-playback-stop".into(),
                    activate: Box::new(|this: &mut Self, _| this.stop_overlay()),
                    ..Default::default()
                }
                .into(),
            );
        } else {
            items.push(
                StandardItem {
                    label: "Start overlay".into(),
                    icon_name: "media-playback-start".into(),
                    activate: Box::new(|this: &mut Self, _| this.start_overlay()),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(
            CheckmarkItem {
                label: "Auto-start with game".into(),
                checked: self.auto_start,
                activate: Box::new(|this: &mut Self, _| this.auto_start = !this.auto_start),
                ..Default::default()
            }
            .into(),
        );
        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Settings…".into(),
                icon_name: "configure".into(),
                // Settings lives inside the browse window rather than its
                // own (#72) — first as its own tab, now (#77) folded into
                // the bottom of Home, so `browse` already lands here
                // directly. `browse` and `settings` are the same subcommand
                // as of #72, but only one code path should exist here, so
                // this goes straight to `browse` rather than through the
                // `settings` alias.
                activate: Box::new(|_, _| run_detached(&["browse"])),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Browse…".into(),
                icon_name: "view-list-details".into(),
                activate: Box::new(|_, _| run_detached(&["browse"])),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Detect account id".into(),
                icon_name: "system-search".into(),
                activate: Box::new(|_, _| run_detached(&["detect-account"])),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Scan Memory".into(),
                icon_name: "view-refresh".into(),
                // A click alone is sufficient consent, matching the CLI's own
                // bar (#72) — no confirmation dialog, no preflight
                // permission/game-running check. Runs on a detached thread
                // (see `run_scan`) so the blocking child wait never stalls
                // the tray's DBus event loop.
                activate: Box::new(|this: &mut Self, _| {
                    let scan_status = this.scan_status.clone();
                    std::thread::spawn(move || run_scan(scan_status));
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self, _| {
                    this.stop_own_overlay();
                    std::process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

/// The binary to re-exec for a subcommand (`overlay`, `browse`,
/// `detect-account`, `mem-scan`): this process's own executable.
///
/// Before the single-binary merge (#69) this looked for a sibling `wf-lite`
/// next to `wf-tray`, falling back to `PATH` — necessary because the tray
/// and the overlay/GUI subcommands lived in separate installed binaries. Now
/// that `wf-tray`'s tray logic is reachable *from* `wf-lite` itself (the
/// merged binary's `tray` subcommand, and its default bare invocation, both
/// call [`run`] in-process), the binary that understands those subcommands is simply whichever executable is currently running — hence
/// `current_exe()` rather than a name lookup. This is a self-re-exec, not a
/// sibling-binary spawn.
///
/// Falls back to bare `wf-lite` (`PATH`) if `current_exe()` fails, matching
/// the old behavior's last resort.
///
/// Note: the standalone `wf-tray` binary (kept for dev/embedding, see the
/// crate docs) doesn't itself parse subcommands, so this only fully works
/// when `run` is running inside `wf-lite` — the merged, distributed binary.
/// Standalone `wf-tray` is for tray UI development, not full end-to-end
/// supervision; use `wf-lite tray` (or a bare `wf-lite`) for that.
fn self_binary() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("wf-lite"))
}

/// Spawn `<self> <args>` and return the child (kept for the supervised overlay).
///
/// Arms `PR_SET_PDEATHSIG` in the child so the kernel sends it `SIGTERM`
/// itself if this (tray) process ever dies without running any cleanup code
/// — `SIGKILL`, an OOM kill, a hard crash. The tray's own `SIGTERM`/`SIGINT`
/// handler in [`run`] covers the cases where it gets a chance to run
/// `stop_own_overlay()` first; this covers the ones where it doesn't. Belt and
/// suspenders — either alone would otherwise leave this plain
/// `Command::spawn()` child (not double-forked) orphaned indefinitely.
fn spawn_self(args: &[&str]) -> std::io::Result<Child> {
    use std::os::unix::process::CommandExt;

    let parent_pid = std::process::id() as libc::pid_t;
    let mut cmd = std::process::Command::new(self_binary());
    cmd.args(args);
    // SAFETY: the closure only calls async-signal-safe functions (`prctl`,
    // `getppid`, `raise`) between fork and exec, as required for `pre_exec`.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may have already died between fork() and the
            // prctl() call above, in which case the death signal was armed
            // too late to ever fire on its own — catch that race here.
            if libc::getppid() != parent_pid {
                libc::raise(libc::SIGTERM);
            }
            Ok(())
        });
    }
    cmd.spawn()
}

/// Fire-and-forget a short `<self> <args>` command, reaping it on a detached
/// thread so it doesn't become a zombie.
fn run_detached(args: &[&str]) {
    match spawn_self(args) {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => tracing::error!("could not run {args:?}: {e}"),
    }
}

/// Run `<self> mem-scan` and fold the outcome into `scan_status` (#72). Only
/// ever called from a dedicated `std::thread::spawn` (see the `Scan Memory`
/// menu item's `activate`), never straight from a synchronous `ksni`
/// callback — `Command::output()` both spawns *and blocks waiting* for the
/// child, and the tray's DBus event loop must never stall on that.
///
/// Deliberately still a subprocess re-exec, not `wf-mem` linked in-process
/// like `wf-browse`'s Home tab (the other half of #72): pulling
/// memory-reading code straight into the tray would contradict this crate's
/// whole crash-isolation design (see the module doc — a scan panic could
/// then take the tray down with it) and would pull `wf-relic`/`wf-cache` in
/// transitively for one menu item. `wf-lite mem-scan` already prints the
/// exact guidance on failure (the setcap-permission hint, or the "not
/// running"/"no session marker" bails) to its own stderr; this only relays
/// the last line of whatever it printed, never re-derives or reformats it.
fn run_scan(scan_status: Arc<Mutex<Option<Result<(), String>>>>) {
    let bin = self_binary();
    let result = match std::process::Command::new(&bin).arg("mem-scan").output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(last_stderr_line(&out.stderr)),
        Err(e) => Err(format!("couldn't run {}: {e}", bin.display())),
    };
    *scan_status.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
}

/// The last non-empty line of a failed child's stderr — `wf-lite mem-scan`'s
/// own errors are single-line (see `wf_mem::process`'s permission hint /
/// not-running / no-marker bails), so this captures the actual message
/// without any surrounding `tracing`/log noise. Falls back to a generic note
/// if stderr was empty or not valid UTF-8 text.
fn last_stderr_line(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "see terminal for details".to_string())
}

/// Truncate `s` to at most `max_chars` characters, marking truncation with a
/// trailing `…` (mirrors `wf-lite`'s own `truncate_str`).
fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars.saturating_sub(1)).chain(['…']).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #69: the overlay supervisor (and the Settings…/Browse…/Detect account
    /// id menu items) must re-exec *this running process's own binary*, not
    /// look up a same-named sibling binary next to it or on `PATH` — that
    /// sibling-lookup was the pre-merge behavior when `wf-tray` and
    /// `wf-lite` were separate installed binaries. Asserting `self_binary()`
    /// equals `current_exe()` pins the self-re-exec behavior even though a
    /// live-game overlay spawn can't be exercised in a unit test.
    #[test]
    fn self_binary_is_current_exe_not_a_sibling_lookup() {
        assert_eq!(self_binary(), std::env::current_exe().unwrap());
    }

    /// Which of these polls the game was reported as exiting on.
    fn exits(polls: &[bool]) -> Vec<bool> {
        let mut game = GamePresence::default();
        polls.iter().map(|&seen| game.observe(seen)).collect()
    }

    #[test]
    fn a_blip_is_not_an_exit() {
        // A mission-end loading screen, twice; a sighting restarts the count.
        assert_eq!(exits(&[true, false, false, true, false, false]), [false; 6]);
    }

    #[test]
    fn sustained_absence_is_one_exit() {
        assert_eq!(exits(&[true, false, false, false, false]), [false, false, false, true, false]);
    }

    #[test]
    fn a_game_that_never_started_never_exits() {
        // Else an overlay started to preview its placement would be stopped.
        assert_eq!(exits(&[false; 5]), [false; 5]);
    }
}

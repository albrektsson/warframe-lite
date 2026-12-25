//! warframe-lite — command-line entry point.
//!
//! Orchestrates the overlay, relic picker, mastery, and live-Fissure/market
//! lookups. Running the binary with **no command runs `tray`** (the tray
//! icon, which auto-starts the overlay when the game appears); `help`/`-h`/
//! `--help` still prints usage ([`print_help`]). Every subcommand is
//! dispatched from `main`. `status` shows live Void Fissures and a bare
//! `<market_slug>` prices that item.
//!
//! `tray`/`browse` run the [`wf_tray`]/[`wf_browse`] crates in-process —
//! they're linked into this binary as libraries, not spawned as
//! separately-installed sibling binaries (see #69). The one place a real
//! child process is still spawned for these subsystems is `wf_tray`'s own
//! overlay supervision, which re-execs this same binary
//! (`std::env::current_exe()`) with the `overlay` subcommand so the overlay
//! can be started/stopped/crash-isolated independently of the tray. There is at
//! most one overlay per user, whoever starts it (see [`wf_config::control`]).
//!
//! `settings` is an alias for `browse` (#72): settings live on that window's
//! Home tab.

use anyhow::Result;
use wf_config::Config;
use wf_data::{http_client, worldstate};
use wf_data::market::MarketClient;

// The real OCR/relic-grid-scan pipeline (`ocr_enabled.rs`) when the `ocr`
// cargo feature is compiled in, or a friendly "not compiled in" stand-in
// (`ocr_disabled.rs`) otherwise — see the root Cargo.toml's `ocr` feature
// and README.md. Both expose the same `pub(crate)` surface, so dispatch
// below and `run_overlay` never need their own `#[cfg]` branches.
#[cfg(feature = "ocr")]
#[path = "ocr_enabled.rs"]
mod ocr;
#[cfg(not(feature = "ocr"))]
#[path = "ocr_disabled.rs"]
mod ocr;
mod account;
mod catalogues;
mod demo;
mod game_log;
#[cfg(feature = "mem-scan")]
mod mem_scan;
mod overlay;
mod relics;
mod screen;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "wf_lite=info,wf_data=info,wf_config=info,wf_log=info,wf_overlay=info,wf_relic=info,wf_ocr=info,wf_tray=info,wf_browse=info".into()
            }),
        )
        .with_target(false)
        .init();

    // An explicit help flag prints usage instead of running anything, so it
    // stays reachable. No command (bare `wf-lite`) no longer does this — see
    // the `tray`/`None` arm below, which makes today's `tray` behavior (tray
    // icon, auto-starts the overlay when the game appears) the default entry
    // point instead (#69).
    match std::env::args().nth(1).as_deref() {
        Some("help") | Some("-h") | Some("--help") => {
            print_help();
            return Ok(());
        }
        _ => {}
    }

    // --- Config + EE.log detection ---------------------------------------
    let config_path = Config::default_path()?;
    let config = Config::load(&config_path)?;
    println!("config:   {}", config_path.display());
    let ee_log = match config.resolve_ee_log() {
        Ok(p) => {
            println!("EE.log:   {}", p.display());
            Some(p)
        }
        Err(e) => {
            println!("EE.log:   NOT FOUND ({e:#})");
            None
        }
    };

    // --- Log subcommands --------------------------------------------------
    match std::env::args().nth(1).as_deref() {
        Some("logstats") => return game_log::log_stats(ee_log),
        Some("logwatch") => return game_log::log_watch(ee_log),
        Some("capture") => return capture_window(std::env::args().nth(2)),
        Some("overlay-png") => return overlay::overlay_png(&config, std::env::args().nth(2)).await,
        Some("overlay") => return overlay::run_overlay(config).await,
        Some(cmd @ ("toggle" | "show" | "hide" | "copy")) => return overlay::overlay_control(cmd),
        Some("ocr") => return ocr::ocr_test(),
        Some("ocr-file") => return ocr::ocr_file(),
        Some("relic-file") => return ocr::relic_file(&config).await,
        Some("mastery") => return account::mastery_cmd(&config).await,
        Some("set-account") => return account::set_account_cmd(&config_path),
        Some("detect-account") => return account::detect_account_cmd(&config, &config_path).await,
        // `settings` now opens the same browse window as `browse` (#72):
        // Settings became a tab inside `wf-browse` rather than its own
        // window, so this is a harmless alias for any existing muscle-memory
        // or scripts — it doesn't auto-select the Settings tab, landing on
        // the new default Home tab instead, same as `browse`.
        Some("settings") | Some("browse") => return run_browse(),
        // No subcommand behaves like `tray`: launch the tray, which
        // auto-starts the overlay when the game window appears (#69).
        None | Some("tray") => return wf_tray::run().await,
        Some("relic") => return relics::relic_eval(&config).await,
        Some("relics") => return relics::relics_cmd(&config).await,
        Some("mastery-plan") => return relics::mastery_plan_cmd(&config).await,
        Some("relic-guide-png") => return relics::relic_guide_png(&config).await,
        Some("relic-grid-file") => return ocr::relic_grid_file().await,
        Some("inventory-grid-file") => return ocr::inventory_grid_file().await,
        Some("relic-scan") => return ocr::relic_scan(&config).await,
        Some("reward-png") => return demo::reward_png(&config).await,
        #[cfg(feature = "mem-scan")]
        Some("mem-scan") => return mem_scan::mem_scan_cmd(&config).await,
        _ => {}
    }

    let client = http_client();

    // --- Live Fissures ----------------------------------------------------
    println!("\n== Fissures ({}) ==", config.platform);
    match worldstate::fetch(&client, &config.platform).await {
        Ok(ws) => print_fissures(&ws),
        Err(e) => println!("  fissure fetch failed: {e:#}"),
    }

    // --- Optional market lookup ------------------------------------------
    // Reached by `status` (fissures only) or a bare `<slug>` (fissures +
    // that item's price); every other command returned from the match above.
    if let Some(slug) = std::env::args().nth(1).filter(|a| a != "status") {
        println!("\n== Market: {slug} ==");
        let market = MarketClient::new(client.clone(), config.market_platform.clone());
        match market.price_summary(&slug).await {
            Ok(s) => println!(
                "  lowest sell: {}  |  highest buy: {}  |  active sellers: {}",
                fmt_plat(s.lowest_sell),
                fmt_plat(s.highest_buy),
                s.active_sellers
            ),
            Err(e) => println!("  market lookup failed: {e:#}"),
        }
    } else {
        println!("\n(tip: pass a warframe.market slug to price it, e.g. `wf-lite mirage_prime_set`)");
    }

    Ok(())
}

/// Print grouped usage. Shown for `help`/`-h`/`--help`. A bare `wf-lite` (no
/// command) no longer prints this — it behaves like `tray` instead (#69).
fn print_help() {
    print!(
        "\
wf-lite — Linux-native Warframe companion (overlay, relic picker, mastery)

USAGE:
    wf-lite <command> [args]        (no command runs `tray`)

RUN IT
    tray                  Tray icon: waits for the game, auto-runs the overlay
                           (also what a bare `wf-lite`, with no command, runs)
    overlay               Show the live overlay (live fissures + relic picker)
    browse                Open the mastery/relic browser (Home/Mastery/Relics/
                           Sell/Settings — `settings` is an alias for this)
    toggle | show | hide  Show/hide a running overlay
    copy                  Copy the current best-pick reward (name + plat) to the clipboard

RELICS & MASTERY
    relics <codes…>       Owned-relic guide: unmastered rewards + prices
    mastery-plan          Unmastered primes + which of your relics drop them
    mastery [id]          Report how many items you've mastered
    detect-account        Auto-detect your account id (EE.log, else game memory)
    set-account <id>      Save your account id for mastery lookup

FISSURES & PRICES
    status                Show live Void Fissures
    <market_slug>         Price an item, e.g. `wf-lite mirage_prime_set`

DIAGNOSTICS
    logstats              Parse EE.log history, report coverage/events
    logwatch              Follow EE.log live, print recognized events
    capture [out.png]     Capture the Warframe window to a PNG
    ocr [x y w h]         OCR the Warframe window (or a region)
    relic [names…]        Evaluate reward names → item, plat, mastery
    relic-scan            Capture + rank the on-screen relic rewards
    reward-png            Render the reward panel to a PNG (offscreen)
    relic-guide-png       Render the relic-guide panel to a PNG (offscreen)

Config: ~/.config/warframe-lite/config.toml   Docs: README.md
"
    );
    #[cfg(feature = "mem-scan")]
    print!(
        "\nPHASE 4 (default-compiled; running it is your live confirmation, see ADR-0013)\n    \
         mem-scan               Read Foundry + Riven state from the live game via memory-reading\n"
    );
}

fn print_fissures(ws: &worldstate::WorldState) {
    let active: Vec<_> = ws.fissures.iter().filter(|f| f.active()).collect();
    println!("  Fissures: {} active", active.len());
    for f in active.iter().take(8) {
        let sp = if f.is_hard { " [SP]" } else { "" };
        let storm = if f.is_storm { " [Storm]" } else { "" };
        println!(
            "    {:<6} {:<13} {:<22} {}{}{}",
            f.tier, f.mission_type, f.node, f.eta(), sp, storm
        );
    }
}

fn fmt_plat(p: Option<u32>) -> String {
    match p {
        Some(v) => format!("{v}p"),
        None => "—".to_string(),
    }
}

/// Capture the Warframe Xwayland window to a PNG and report its geometry.
fn capture_window(out: Option<String>) -> Result<()> {
    let out = out.unwrap_or_else(|| "warframe-capture.png".to_string());
    println!("\n== Capturing Warframe window ==");
    let cap = wf_capture::capture_warframe(None)?;
    println!(
        "  captured {}x{} at root ({}, {})",
        cap.image.width(),
        cap.image.height(),
        cap.root_x,
        cap.root_y
    );
    cap.image.save(&out).map_err(|e| anyhow::anyhow!("saving {out}: {e}"))?;
    println!("  saved to {out}");
    Ok(())
}

/// Run the browse window in-process (the `wf_browse` crate is linked into
/// `wf-lite`, not shelled out to as a separate installed binary — see #69).
/// Both `wf-lite`'s `browse` subcommand and its `settings` alias (#72: the
/// standalone settings window was folded into `wf-browse`'s tab bar) land
/// here.
///
/// Called directly (not via `spawn_blocking`, unlike `run_overlay`'s calloop
/// loop): `eframe`/`winit` panics if its event loop is created off the
/// process's actual main thread ("Initializing the event loop outside of the
/// main thread is a significant cross-platform compatibility hazard" —
/// confirmed live in this environment), and `spawn_blocking` runs its
/// closure on a tokio blocking-pool thread, not the main thread. `main`'s
/// `#[tokio::main]` `block_on` drives the async body on the real main thread
/// itself, so a direct, synchronous call here blocks that same thread until
/// the window closes — fine, since this is the last thing `main` does
/// before returning; nothing else needs that thread meanwhile.
fn run_browse() -> Result<()> {
    wf_browse::run().map_err(|e| anyhow::anyhow!("browse window failed: {e}"))
}

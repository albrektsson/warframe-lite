//! `wf-browse` — warframe-lite's window. It opens on the Now tab, which says
//! what to run, finish and sell; the other tabs have everything: which primes
//! you've mastered, which Owned relics can still get you there, which are
//! worth selling instead of cracking, and which owned relic's crack has the
//! best odds of a valuable already-mastered part to sell.
//!
//! Read-only for the *values* the OCR scan of the in-game Void Relics screen
//! produces (via `wf-lite overlay`) — the only source of Owned relic counts
//! (see ADR-0001, ADR-0003). The Owned tab's clear/reset actions are a narrow
//! exception (delete-only, user-initiated, see ADR-0010), for entries the
//! scanner itself can never observe as depleted.
//!
//! [`run`] is what `wf-lite`'s `browse` subcommand calls. `wf-lite` sets up
//! `tracing`; this crate only logs to it.
//!
//! The relic catalogue, mastery, and Sell/Farm-tab prices are loaded once, but
//! never block the window from opening: [`run`] shows it immediately and
//! runs [`load_data`] on a background task, so every tab that depends on it
//! (Mastery, Relics & Plan, Buy or Farm, Sell, Farm) shows the load's step
//! list until it lands — each step naming whether it reads a local file or
//! which website it asks (see [`progress`]). The same list, and the last Scan
//! Memory's, stay under the Home tab's "Data sources" afterwards.
//!
//! The Relics & Plan, Sell, and Farm tabs' Owned relic counts and
//! active-Fissure flag stay live after that: the same background task
//! ([`poll`]) re-reads `owned-relics.json` and re-fetches world state every
//! [`POLL_INTERVAL`] while the window is open, so they catch up with a scan
//! happening in another window without a restart.

mod cells;
mod data;
mod lazy;
mod progress;
mod tabs;
mod theme;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cells::*;
use data::*;
use eframe::egui;
use lazy::{Lazy, LazyMap};
use progress::{Progress, StepLog, StepState};
use tabs::{
    ducats::*, farm::*, home::*, mastery::*, now::*, owned::*, primes::*, relic_plan::*, relic_value::*, rivens::*, sell::*,
};
use theme::*;
use wf_data::config::Config;
use wf_data::market::PriceSummary;
use wf_data::worldstate::Fissure;
use wf_relic::{
    DecodedRiven, DucatPick, EquipmentCategory, EvRefinement, FarmPick, ItemIndex, MasteryEntry,
    MasterySet, OwnedInventory, OwnedParts, OwnedRivens, PartMarketInfo, PartQuantities, PrimePart, PrimePlan, RelicIndex,
    RelicInfo, RelicPick, RivenTypeVerdict, RivenVerdict, CATEGORY_ORDER,
};

/// Repaint cadence while [`BrowseApp::loaded`] is still `None`, so the
/// "Loading…" placeholder resolves promptly instead of waiting out a full
/// [`POLL_INTERVAL`] for the next scheduled repaint.
const LOADING_REPAINT: Duration = Duration::from_millis(200);

/// The warframe-lite mark, same bundled PNG as the tray icon, decoded
/// into egui's plain-RGBA `IconData` (unlike ksni's tray pixmap, no ARGB
/// byte-order swap needed).
fn app_icon() -> egui::IconData {
    let bytes = include_bytes!("../assets/icon.png");
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let img = img.to_rgba8();
            let (width, height) = (img.width(), img.height());
            egui::IconData { rgba: img.into_vec(), width, height }
        }
        Err(e) => {
            tracing::error!("failed to decode bundled window icon: {e}");
            egui::IconData::default()
        }
    }
}

/// `path`'s modification time, `None` if it doesn't exist (yet) or can't be
/// read — see [`BrowseApp::sync_external_account_id`].
fn config_modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Open the browse window and run its event loop until closed. Must be called
/// from within a tokio runtime, which its background loading runs on.
pub fn run() -> eframe::Result<()> {
    let config_path = Config::default_path().unwrap_or_else(|_| PathBuf::from("config.toml"));
    let config = Config::load(&config_path).unwrap_or_default();

    let rt_handle = tokio::runtime::Handle::current();
    let loaded: Arc<Mutex<Option<Loaded>>> = Arc::new(Mutex::new(None));
    // Hand-curated, so loaded once synchronously here (a local disk read, no
    // network) rather than through the background `load_data`/`poll` path —
    // this window is the only writer, so there's nothing else to catch up
    // with (see ADR-0004).
    let wishlist = wf_relic::wishlist::load();
    // For the Relics EV tab's on-demand, per-relic price fetch — a separate
    // client/platform from `load_data`'s own (which stays scoped to its
    // background task) rather than threading one shared instance across both.
    let client = wf_data::http_client();
    let market_platform = config.market_platform.clone();
    // The Relics & Plan tab's lazy, auto-retrying relic-level sell prices and
    // Set prices (see ADR-0012) — empty until a tab that needs them
    // (Relics & Plan/Sell for relic prices, Relics & Plan/Buy or Farm for Set
    // prices) is first viewed. Shared between `BrowseApp` (which triggers and
    // reads fetches from the UI thread) and `load_and_poll`/`poll` (which
    // fold a snapshot into `Live::compute` every tick).
    let relic_prices = LazyPrices::default();
    let set_prices = LazyPrices::default();
    // The Rivens tab's own client (ADR-0020) — built once here, not per
    // fetch, so its token-bucket rate limiter persists for the whole
    // session (see `BrowseApp::riven_market`'s doc). `load_data` never calls
    // `auctions_for`, so this isn't shared with `load_and_poll`.
    let riven_market =
        wf_data::riven_market::RivenMarketClient::new(client.clone(), market_platform.clone());
    // `load_data` (catalogue/mastery/quantity fetches, plus a price lookup per
    // owned relic) runs in the background rather than blocking the window
    // from opening at all — see the module docs and `BrowseApp`'s "Loading…"
    // placeholder.
    //
    // The Settings section (#72, folded into Home at #77) needs its own long-lived, mutable `Config`
    // to edit and save —
    // cloned here *before* `config` is moved into `load_and_poll`, so a
    // change made on that tab doesn't retroactively affect the background
    // loader/poller's own copy (that copy only drives fissure-refresh
    // polling, so this doesn't affect the settings tab's own anchor/margin/
    // opacity/fissures fields live-applying to a running overlay — see
    // `settings_tab`'s docs).
    let settings_config = config.clone();
    // Lets `BrowseApp::spawn_scan` wake `poll` immediately once a Scan
    // Memory run lands fresh data, instead of leaving tabs stale for up to
    // `POLL_INTERVAL` — see `PollArgs::scan_notify`'s docs.
    let scan_notify = Arc::new(tokio::sync::Notify::new());
    // The startup load's and the latest Scan Memory's step lists (see
    // `progress`): written by the background tasks, rendered by the UI.
    let load_progress = startup_progress();
    let scan_progress: SharedScanProgress = Arc::new(Mutex::new(None));
    // The account id as the Home tab has it, so `poll` can read a new account's
    // mastery as soon as one is set.
    let (account, account_changes) = tokio::sync::watch::channel(config.account_id.clone());
    rt_handle.spawn(load_and_poll(
        loaded.clone(),
        config,
        account_changes,
        relic_prices.clone(),
        set_prices.clone(),
        scan_notify.clone(),
        load_progress.clone(),
        scan_progress.clone(),
    ));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("warframe-lite browse")
            // Resizable, wider default than the old fixed 700x700 (#77) —
            // the grouped two-tier nav (see `Group`) and denser tabs like
            // Mastery/Relics & Plan need more room to breathe.
            .with_inner_size([1040.0, 720.0])
            .with_min_inner_size([760.0, 560.0])
            .with_icon(app_icon())
            // Matches `packaging/warframe-lite.desktop`'s filename, which is
            // how the Wayland compositor's taskbar looks up an app icon for
            // xdg-shell clients — `with_icon`'s pixel buffer alone only
            // covers X11 (`_NET_WM_ICON`); without a matching app_id a
            // KDE/Wayland taskbar falls back to some unrelated default (seen
            // showing the system default browser's icon instead).
            .with_app_id("warframe-lite"),
        ..Default::default()
    };
    eframe::run_native(
        "warframe-lite browse",
        options,
        Box::new(move |cc| {
            apply_theme(&cc.egui_ctx, settings_config.ui.font_scale);
            Ok(Box::new(BrowseApp::new(
                loaded,
                wishlist,
                rt_handle,
                client,
                market_platform,
                relic_prices,
                set_prices,
                riven_market,
                settings_config,
                config_path,
                account,
                scan_notify,
                load_progress,
                scan_progress,
            )))
        }),
    )
}

/// Lazily fetched platinum prices (ADR-0012): relic-level sell prices by market
/// slug and Set prices by built-prime name, each shared by every tab that shows
/// them and by the `poll` task, which folds a snapshot into each
/// [`Live::compute`] tick; plus the Farm and Ducats tabs' own.
type LazyPrices = LazyMap<u32>;

/// Lazily fetched Riven Verdicts by `weapon_unique_name` (ADR-0020). Only the
/// Rivens tab reads them.
type LazyVerdicts = LazyMap<RivenTypeVerdict>;

/// The browser's tabs. Now, which answers what to run, build and sell without
/// a click, is selected on open — see `BrowseApp::new`. Settings used to be its own tab too, but
/// folded into Home (#77) — this app doesn't have enough options to earn a
/// dedicated destination. Reachable through [`Group`]'s two-tier nav rather
/// than a single flat row (#77) — see `impl eframe::App for BrowseApp`.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Now,
    Primes,
    Home,
    Mastery,
    Relics,
    RelicsEv,
    BuyOrFarm,
    Sell,
    Farm,
    Rivens,
    Ducats,
    Owned,
}

impl Tab {
    /// Display label — distinct from the variant name so each one says what
    /// it acts on (#77): a *relic* (the thing you crack) or a *Prime Part*
    /// (what a relic drops, that builds a prime). The old flat "Market"
    /// grouping bundled Sell/Farm (relic-level) with Ducats (part-level)
    /// under one unclear label; [`Group::Relics`] now only groups
    /// relic-level tabs, and Ducats/Buy or Farm Parts stay visibly
    /// part-level.
    fn label(&self) -> &'static str {
        match self {
            Tab::Now => "Now",
            Tab::Primes => "Primes",
            Tab::Home => "Home",
            Tab::Mastery => "Mastery",
            Tab::Relics => "Relic Plan",
            Tab::RelicsEv => "Relic Value",
            Tab::BuyOrFarm => "Buy or Farm Parts",
            Tab::Sell => "Sell Relics",
            Tab::Farm => "Farm Relics",
            Tab::Rivens => "Rivens",
            Tab::Ducats => "Ducats",
            Tab::Owned => "Owned Relics",
        }
    }

    /// Whether the tab lists unmastered Primes, and so needs a warning while
    /// mastery is unknown.
    fn uses_mastery(&self) -> bool {
        match self {
            Tab::Primes | Tab::Mastery | Tab::Relics | Tab::BuyOrFarm | Tab::Sell | Tab::Farm | Tab::Ducats => true,
            // Now says itself what it does without.
            Tab::Now | Tab::Home | Tab::RelicsEv | Tab::Rivens | Tab::Owned => false,
        }
    }
}

/// The shell's top-level nav (#77) — five groups instead of the old flat
/// 10-tab row (or the five-group "Home/Plan/Market/Owned/Settings" first
/// pass): Settings folds into Home rather than staying a destination of its
/// own, and `Relics`/`Rivens`/`Ducats` split by *what they act on* rather
/// than being lumped into one "Market" group. `Relics` is every owned-relic
/// action (inventory, sell-whole, crack-for-parts, plus the relic-catalogue
/// reference); `Rivens` is the riven-economy view (decode/price/verdict,
/// per `docs/specs/riven-browse-tab.md` §5 — a riven isn't a Prime Part, so
/// it doesn't fold into `Ducats` despite both being single-tab "is this
/// worth anything" valuation views); `Ducats` is the one Prime-Part
/// (post-crack) action; `Progress` is explicitly "parts you still need."
/// Positioned between `Relics` and `Ducats` (owned-relic economy → riven
/// economy → prime-part economy).
#[derive(Clone, Copy, PartialEq)]
enum Group {
    Now,
    Primes,
    Home,
    Progress,
    Relics,
    Rivens,
    Ducats,
}

impl Group {
    fn label(&self) -> &'static str {
        match self {
            Group::Now => "Now",
            Group::Primes => "Primes",
            Group::Home => "Home",
            Group::Progress => "Progress",
            Group::Relics => "Relics",
            Group::Rivens => "Rivens",
            Group::Ducats => "Ducats",
        }
    }

    fn of(tab: Tab) -> Self {
        match tab {
            Tab::Now => Group::Now,
            Tab::Primes => Group::Primes,
            Tab::Home => Group::Home,
            Tab::Mastery | Tab::Relics | Tab::BuyOrFarm => Group::Progress,
            Tab::Owned | Tab::Sell | Tab::Farm | Tab::RelicsEv => Group::Relics,
            Tab::Rivens => Group::Rivens,
            Tab::Ducats => Group::Ducats,
        }
    }

    fn children(&self) -> &'static [Tab] {
        match self {
            Group::Progress => &[Tab::Mastery, Tab::Relics, Tab::BuyOrFarm],
            Group::Relics => &[Tab::Owned, Tab::Sell, Tab::Farm, Tab::RelicsEv],
            // Single tab, no children — same shape as `Group::Ducats`.
            Group::Now | Group::Primes | Group::Home | Group::Rivens | Group::Ducats => &[],
        }
    }

    fn default_tab(&self) -> Tab {
        match self {
            Group::Now => Tab::Now,
            Group::Primes => Tab::Primes,
            Group::Home => Tab::Home,
            Group::Progress => Tab::Mastery,
            // Opens on the inventory itself, not an action on it.
            Group::Relics => Tab::Owned,
            Group::Rivens => Tab::Rivens,
            Group::Ducats => Tab::Ducats,
        }
    }
}

const GROUPS: [Group; 7] =
    [Group::Now, Group::Primes, Group::Home, Group::Progress, Group::Relics, Group::Rivens, Group::Ducats];

struct BrowseApp {
    tab: Tab,
    /// The Home tab's own sub-nav (see [`HomeSubTab`]).
    home_sub_tab: HomeSubTab,
    // Each tab's own controls.
    now: NowView,
    primes: PrimesView,
    mastery: MasteryView,
    relic_plan: PlanView,
    relic_value: ValueView,
    sell: SellView,
    farm: FarmView,
    ducats: DucatsView,
    owned: OwnedView,
    rivens: RivensView,
    /// `None` until the background [`load_and_poll`] task finishes; its
    /// `live` field is refreshed in place afterward by [`poll`] every
    /// [`POLL_INTERVAL`].
    loaded: Arc<Mutex<Option<Loaded>>>,
    /// The hand-curated equipment wishlist, loaded once at launch and
    /// written back to `wishlist.json` on every mark/unmark (ADR-0004). No
    /// polling: this window is the only writer.
    wishlist: wf_relic::Wishlist,
    /// Per-relic reward pricing for the Relics EV tab's lazy, on-expand fetch
    /// (see [`RelicPriceState`]) — written to by tasks spawned on
    /// [`Self::rt_handle`], read every frame to render EV/plat once ready.
    /// Unrelated to the Relics & Plan tab's own lazy pricing below despite
    /// the similar name — this one fetches a whole relic's reward map at
    /// once, keyed by relic display, and is never retried.
    relic_ev_prices: Arc<Mutex<HashMap<String, RelicPriceState>>>,
    /// The Relics & Plan tab's lazy, auto-retrying relic-level sell prices
    /// (keyed by market slug) and Set prices (keyed by built-prime name) —
    /// see [`LazyPrices`] and ADR-0012. Shared with `load_and_poll`/`poll`
    /// (via `main`), which fold a snapshot into every `Live::compute` tick.
    relics_plan_relic_prices: LazyPrices,
    relics_plan_set_prices: LazyPrices,
    /// The Farm tab's prices, by reward name.
    reward_prices: LazyPrices,
    /// The Ducats tab's prices, by [`wf_relic::reward_label`].
    part_prices: LazyPrices,
    /// The best buyer's offer by market slug, filled by every price fetch.
    offers: LazyPrices,
    /// Handle onto `main`'s tokio runtime, so the Relics EV tab can spawn an
    /// on-demand price fetch from inside `eframe::App::ui` (which runs
    /// synchronously on the UI thread, unlike [`load_and_poll`]/[`poll`]).
    rt_handle: tokio::runtime::Handle,
    /// Shared HTTP client for on-demand price fetches — separate from
    /// `load_data`'s own (which stays scoped to its background task). Also
    /// what the Home tab's Scan Memory action uses (#72).
    client: reqwest::Client,
    market_platform: String,
    /// The Settings section's own long-lived, mutable `Config` — cloned from
    /// the launch-time config before it was moved into `load_and_poll` (see
    /// `run`'s docs). A change here does not
    /// retroactively affect the background loader/poller's own copy.
    config: Config,
    config_path: PathBuf,
    /// Tells [`poll`] when `config`'s account id changes.
    account: tokio::sync::watch::Sender<Option<String>>,
    /// Editable text buffer for the Settings section's account id field —
    /// doubles as the Home tab's "account set?" readout (#72), same as
    /// `SettingsApp::account_id`.
    account_id: String,
    /// `config_path`'s modification time as of the last
    /// [`Self::sync_external_account_id`] check — a change means something
    /// outside this window (`wf-lite set-account`/`detect-account`, the
    /// tray's "Detect account id") rewrote the config.
    config_mtime: Option<std::time::SystemTime>,
    /// The Settings section's own status line (Save/Detect/Copy feedback) —
    /// named distinctly from `scan_status` (the Home tab's Scan Memory
    /// result) so the two are never confused.
    settings_status: String,
    /// Whether a Scan Memory task is currently in flight. UI-thread-only
    /// (not shared with the spawned task): set on click, cleared once
    /// `home_tab` observes `scan_status` land a fresh result.
    scanning: bool,
    /// The Home tab's Scan Memory result (#72), written by a task spawned on
    /// `rt_handle` and read every frame `home_tab` renders. `Ok(summary
    /// text)` on success, `Err(display text)` on failure — every `wf_mem`
    /// error propagates via its own `Display` verbatim (e.g. the exact
    /// `sudo setcap cap_sys_ptrace=+ep <path>` hint), never reworded here.
    scan_status: Arc<Mutex<Option<Result<String, String>>>>,
    /// Whether the last `demo-on` we sent actually landed (see
    /// [`Self::sync_demo_mode`]) — drives the Home tab's drag-to-place
    /// preview into showing curated content on a running overlay.
    demo_active: bool,
    /// When the last `demo-on` landed — demo mode is a lease the overlay drops
    /// after [`wf_data::config::control::DEMO_LEASE`] without a refresh (#125), so
    /// [`Self::sync_demo_mode`] re-sends it every
    /// [`wf_data::config::control::DEMO_RENEW`] while the preview is wanted.
    demo_renewed: Option<std::time::Instant>,
    /// Set once we've fired an auto-launch attempt for the current "trying
    /// to reach demo mode" stretch, so a still-starting overlay's control
    /// socket not existing yet doesn't spawn a second overlay process on
    /// every retry — see [`Self::sync_demo_mode`].
    overlay_launch_tried: bool,
    /// Whether [`Self::drag_to_place`]'s mock overlay box is currently
    /// being dragged.
    dragging_placement: bool,
    /// Cursor position minus the dragged box's top-left corner, captured on
    /// drag start — see [`Self::drag_to_place`].
    drag_offset: egui::Vec2,
    /// The Riven browse tab's bundled polarity icons (ADR-0019), loaded on
    /// first render of [`Self::rivens_tab`] — `None` until then, since
    /// loading needs an `egui::Context` that isn't available in [`Self::new`].
    polarity_icons: Option<PolarityIcons>,
    /// The Rivens tab's lazy, auto-retrying per-weapon Verdict fetch state
    /// (ADR-0020, mirrors `relics_plan_relic_prices`/`.set_prices` above) —
    /// see [`lazy`]. Not shared with `load_and_poll`/`poll`: nothing
    /// outside this tab's own render ever reads a Verdict.
    riven_verdicts: LazyVerdicts,
    /// Bound to `client`/`market_platform` above, but kept as its own
    /// long-lived client (rather than built fresh per fetch, unlike
    /// `ensure_lazy_prices`'s `MarketClient`) because it carries its own
    /// token-bucket rate limiter (ADR-0020) that must persist for the whole
    /// session — a fresh client per fetch would reset that budget on every
    /// tab re-render instead of throttling it session-wide.
    riven_market: wf_data::riven_market::RivenMarketClient,
    /// The Rivens tab's bulk historical-price-stats prefetch (see
    /// [`RivenBulkStatsState`]) — a single whole-dataset fetch, triggered
    /// once per session on first view of the tab, unlike the per-weapon
    /// [`LazyVerdicts`] above. Drives the tab's Price sort and Useless
    /// filter, plus the header's placeholder price estimate ahead of the
    /// live Verdict resolving.
    riven_bulk_stats: Arc<Mutex<RivenBulkStatsState>>,
    /// Signals `load_and_poll`'s background [`poll`] loop to wake immediately
    /// after a Scan Memory run — see [`spawn_scan`](Self::spawn_scan) and
    /// `PollArgs::scan_notify`'s docs.
    scan_notify: Arc<tokio::sync::Notify>,
    /// The startup data load's step list (see [`load_data`]) — shown in
    /// place of a bare "Loading…" and kept on the Home tab afterwards.
    load_progress: Progress,
    /// The latest Scan Memory run's step list, if one has run this session.
    scan_progress: SharedScanProgress,
}

impl BrowseApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        loaded: Arc<Mutex<Option<Loaded>>>,
        wishlist: wf_relic::Wishlist,
        rt_handle: tokio::runtime::Handle,
        client: reqwest::Client,
        market_platform: String,
        relics_plan_relic_prices: LazyPrices,
        relics_plan_set_prices: LazyPrices,
        riven_market: wf_data::riven_market::RivenMarketClient,
        config: Config,
        config_path: PathBuf,
        account: tokio::sync::watch::Sender<Option<String>>,
        scan_notify: Arc<tokio::sync::Notify>,
        load_progress: Progress,
        scan_progress: SharedScanProgress,
    ) -> Self {
        let account_id = config.account_id.clone().unwrap_or_default();
        let config_mtime = config_modified(&config_path);
        Self {
            tab: Tab::Now,
            home_sub_tab: HomeSubTab::Overview,
            now: NowView::default(),
            primes: PrimesView::default(),
            mastery: MasteryView::default(),
            relic_plan: PlanView::default(),
            relic_value: ValueView::default(),
            sell: SellView::default(),
            farm: FarmView::default(),
            ducats: DucatsView::default(),
            owned: OwnedView::default(),
            rivens: RivensView::default(),
            loaded,
            wishlist,
            relic_ev_prices: Arc::new(Mutex::new(HashMap::new())),
            relics_plan_relic_prices,
            relics_plan_set_prices,
            reward_prices: LazyPrices::default(),
            part_prices: LazyPrices::default(),
            offers: LazyPrices::default(),
            rt_handle,
            client,
            market_platform,
            config,
            config_path,
            account,
            account_id,
            config_mtime,
            settings_status: String::new(),
            scanning: false,
            scan_status: Arc::new(Mutex::new(None)),
            demo_active: false,
            demo_renewed: None,
            overlay_launch_tried: false,
            dragging_placement: false,
            drag_offset: egui::Vec2::ZERO,
            polarity_icons: None,
            riven_verdicts: LazyVerdicts::default(),
            riven_market,
            riven_bulk_stats: Arc::new(Mutex::new(RivenBulkStatsState::NotStarted)),
            scan_notify,
            load_progress,
            scan_progress,
        }
    }

    /// Derive `f` from the background-loaded state, or show the "Loading…"
    /// placeholder and return `None` if [`load_and_poll`] hasn't finished yet
    /// — the shared gate every tab that depends on [`Loaded`] opens with.
    fn loaded_or_placeholder<T>(&self, ui: &mut egui::Ui, f: impl FnOnce(&Loaded) -> T) -> Option<T> {
        let result = lock_loaded(&self.loaded).as_ref().map(f);
        if result.is_none() {
            let log = self.load_progress.snapshot();
            let (done, total) = log.counts();
            ui.heading(format!("Loading your data… ({done} of {total} steps)"));
            ui.label(
                egui::RichText::new(
                    "Every data tab waits for these steps. Each line says where its data comes from: \
                     a local file, or a request to the named website.",
                )
                .weak(),
            );
            ui.add_space(6.0);
            progress_grid(ui, &log);
        }
        result
    }

    /// Have `map` fetch whichever of these `(key, market slug)` prices are due.
    /// Every tab that shows prices calls this every frame it renders (ADR-0012).
    fn ensure_lazy_prices(&self, needed: Vec<(String, String)>, map: &LazyPrices) {
        let (client, platform) = (self.client.clone(), self.market_platform.clone());
        let offers = self.offers.clone();
        map.ensure(&self.rt_handle, needed, |due, landing| async move {
            let market = wf_data::market::MarketClient::new(client, platform);
            let cache = wf_relic::price_cache();
            let ask = price_lookup(&cache, &market);
            let lookup = |slug: String| {
                let ask = ask(slug.clone());
                let (cache, offers) = (&cache, &offers);
                async move {
                    let result = ask.await;
                    // Nothing cached means the fetch failed, not that nobody buys.
                    if let Some(price) = cache.get(&slug) {
                        offers.put(&slug, price.value.highest_buy);
                    }
                    result
                }
            };
            lazy::fetch_batch(due, lookup, |key, plat, status| landing.land(key, plat, status)).await;
            cache.save();
        });
    }

}

impl BrowseApp {
    fn show_tab(&mut self, ui: &mut egui::Ui) {
        if self.tab.uses_mastery() {
            let unknown = lock_loaded(&self.loaded).as_ref().and_then(|l| l.mastery.unknown_because());
            if let Some(why) = unknown {
                ui.colored_label(
                    STALE_COLOR,
                    format!("Your mastery is unknown: {why}. Every Prime is treated as if unmastered."),
                );
            }
        }
        match self.tab {
            Tab::Now => self.now_tab(ui),
            Tab::Primes => self.primes_tab(ui),
            Tab::Home => self.home_tab(ui),
            Tab::Mastery => self.mastery_tab(ui),
            Tab::Relics => self.relics_tab(ui),
            Tab::RelicsEv => self.relics_ev_tab(ui),
            Tab::BuyOrFarm => self.buy_or_farm_tab(ui),
            Tab::Sell => self.sell_tab(ui),
            Tab::Farm => self.farm_tab(ui),
            Tab::Rivens => self.rivens_tab(ui),
            Tab::Ducats => self.ducats_tab(ui),
            Tab::Owned => self.owned_tab(ui),
        }
    }
}

impl eframe::App for BrowseApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Keep repainting at the poll cadence even with no user input, so the
        // Relics & Plan/Sell/Farm tabs pick up the background poller's
        // updates without needing a mouse move to trigger a redraw. While the
        // initial background load hasn't landed yet, repaint much faster so
        // the "Loading…" placeholders resolve promptly instead of waiting out
        // a full POLL_INTERVAL.
        let prices =
            [&self.relics_plan_relic_prices, &self.relics_plan_set_prices, &self.reward_prices, &self.part_prices];
        let up_to_date = lock_loaded(&self.loaded)
            .as_ref()
            .is_some_and(|l| l.mastery.account == self.config.account_id);
        let still_loading = !up_to_date
            || prices.iter().any(|p| p.is_loading())
            || self
                .scan_progress
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_some_and(|p| !p.snapshot().is_finished());
        ui.ctx().request_repaint_after(if still_loading { LOADING_REPAINT } else { POLL_INTERVAL });

        self.sync_demo_mode(ui.ctx());
        self.sync_external_account_id();
        self.account.send_if_modified(|current| {
            let changed = *current != self.config.account_id;
            if changed {
                current.clone_from(&self.config.account_id);
            }
            changed
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let current_group = Group::of(self.tab);

            // Primary row: larger, so it reads as the main nav. No
            // `.strong()` here — `apply_theme` points strong text at the
            // same ACCENT color `selectable_label` fills the selected tab
            // with, so a selected "strong" label would render as invisible
            // teal-on-teal text (hit this exact bug while prototyping).
            ui.horizontal(|ui| {
                for g in GROUPS {
                    let text = egui::RichText::new(g.label()).size(16.0);
                    if ui.selectable_label(current_group == g, text).clicked() {
                        self.tab = g.default_tab();
                    }
                    ui.add_space(6.0);
                }
            });

            // Sub-tab row: smaller, nested in a darker band, only shown for
            // a group that actually has children — so the two nav tiers are
            // told apart at a glance instead of reading as one flat row of
            // same-weight buttons (#77).
            if !current_group.children().is_empty() {
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for &child in current_group.children() {
                                let text = egui::RichText::new(child.label()).size(12.5);
                                if ui.selectable_label(self.tab == child, text).clicked() {
                                    self.tab = child;
                                }
                            }
                        });
                    });
            }
            ui.separator();

            self.show_tab(ui);
        });
    }

    /// `sync_demo_mode` only turns demo mode back off from inside `ui`
    /// (called every frame while the window is open) when focus/tab state
    /// changes — closing the window stops those frames from ever running
    /// again, so without this, a demo-on left active right before close
    /// (the common case: the Home tab is still focused when you click the
    /// close button) would strand the overlay showing curated content
    /// forever, with nothing left running that could ever send `demo-off`.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.demo_active {
            let _ = wf_data::config::control::send(&wf_data::config::control::Command::DemoOff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One relic that drops a mastered and an unmastered Prime's part, both
    /// owned, plus one riven.
    fn loaded(mastery: Mastery) -> Loaded {
        let reward = |item: &str| wf_relic::RelicReward {
            item_name: item.to_string(),
            rarity: "Rare".to_string(),
            intact_chance: 2.0,
            radiant_chance: 10.0,
        };
        let index = RelicIndex::new(vec![RelicInfo {
            tier: "Axi".to_string(),
            code: "A1".to_string(),
            display: "Axi A1".to_string(),
            rewards: vec![reward("Ash Prime Systems Blueprint"), reward("Volt Prime Systems Blueprint")],
        }]);
        let quantities = PartQuantities::from_entries_for_test(vec![
            ("Ash Prime".to_string(), "Systems".to_string(), 1),
            ("Volt Prime".to_string(), "Systems".to_string(), 1),
        ]);
        let mut owned = wf_relic::OwnedRelics::new();
        wf_relic::apply_confirmed_count(&mut owned, "Axi A1", wf_relic::Refinement::Intact, 3, wf_relic::Source::MemScan);
        let mut parts = wf_relic::OwnedPrimeParts::new();
        let ash = PrimePart { prime: "Ash Prime".to_string(), part: "Systems".to_string() };
        wf_relic::owned_parts::apply_count(&mut parts, &ash, 2, wf_relic::Source::MemScan);
        let riven = DecodedRiven {
            weapon_name: "Acrid".to_string(),
            weapon_unique_name: "/acrid".to_string(),
            mod_category: wf_relic::RivenModCategory::Pistol,
            polarity: None,
            mastery_req: None,
            rank: 0,
            rerolls: 0,
            stats: Vec::new(),
        };
        let item_index = ItemIndex::new(Vec::new());
        let fissure = Fissure {
            node: "Hepit (Void)".to_string(),
            mission_type: "Capture".to_string(),
            tier: "Axi".to_string(),
            expiry: "2999-01-01T00:00:00Z".to_string(),
            ..Default::default()
        };
        let live = Live::compute(
            Some(&wf_data::cache::Stamped { fetched_at: wf_data::cache::now_unix(), value: owned }),
            &OwnedParts::new(parts, true),
            &vec![riven],
            &StaticData { index: &index, mastery: &mastery.set, quantities: &quantities, item_index: &item_index },
            &Prices::default(),
            vec![fissure],
        );
        Loaded {
            mastery_rows: wf_relic::mastery_browser(&index, &mastery.set),
            mastery,
            live,
            quantities: Arc::new(quantities),
            part_market: Arc::new(HashMap::new()),
            index: Arc::new(index),
            item_slugs: Arc::new(item_slugs(&item_index)),
            last_prices: Arc::new(HashMap::new()),
            item_index: Arc::new(item_index),
            riven_slug_by_weapon: Arc::new(HashMap::new()),
        }
    }

    fn collect_text(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(text) => {
                out.push_str(text.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_text(s, out)),
            _ => {}
        }
    }

    fn app(rt: &tokio::runtime::Runtime, mastery: Mastery) -> BrowseApp {
        let client = wf_data::http_client();
        BrowseApp::new(
            Arc::new(Mutex::new(Some(loaded(mastery)))),
            wf_relic::Wishlist::new(),
            rt.handle().clone(),
            client.clone(),
            "pc".to_string(),
            LazyPrices::default(),
            LazyPrices::default(),
            wf_data::riven_market::RivenMarketClient::new(client, "pc"),
            Config::default(),
            PathBuf::from("config.toml"),
            tokio::sync::watch::channel(None).0,
            Arc::new(tokio::sync::Notify::new()),
            startup_progress(),
            Arc::new(Mutex::new(None)),
        )
    }

    /// Never driven, so the fetches the tabs ask for never reach the network.
    fn idle_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    /// All text `tab` draws.
    fn drawn(app: &mut BrowseApp, tab: Tab) -> String {
        app.tab = tab;
        let ctx = egui::Context::default();
        let mut text = String::new();
        // Grids and scroll areas settle their size on the second pass.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1040.0, 720.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.show_tab(ui));
            output.textures_delta.clear();
            text.clear();
            output.shapes.iter().for_each(|s| collect_text(&s.shape, &mut text));
        }
        text
    }

    fn known_mastery() -> Mastery {
        let set = Arc::new(MasterySet::of_primes_for_test(&["Ash Prime"]));
        Mastery { set, account: None }
    }

    #[test]
    fn every_tab_draws_what_was_loaded() {
        let rt = idle_runtime();
        let mut app = app(&rt, known_mastery());
        // Owned Relics reads the inventory on disk, so only that it draws is
        // checked; everything else shows the data above.
        for (tab, expected) in [
            (Tab::Now, "Run Axi A1 Intact"),
            (Tab::Primes, "Missing Systems"),
            (Tab::Home, "Scan Memory"),
            (Tab::Mastery, "1 / 2 mastered"),
            (Tab::Relics, "Volt Prime"),
            (Tab::RelicsEv, "Axi  (1)"),
            (Tab::BuyOrFarm, "Volt Prime"),
            (Tab::Sell, "Axi A1"),
            (Tab::Farm, "Ash Prime Systems Blueprint"),
            (Tab::Rivens, "Acrid"),
            (Tab::Ducats, "Ash Prime Systems"),
            (Tab::Owned, ""),
        ] {
            let text = drawn(&mut app, tab);
            assert!(text.contains(expected), "{}: no {expected:?} in\n{text}", tab.label());
            assert!(!text.contains("mastery is unknown"), "{}", tab.label());
        }
    }

    #[test]
    fn the_now_tab_draws_a_search_answer_and_a_squad_invite() {
        let rt = idle_runtime();
        let mut app = app(&rt, known_mastery());
        app.now = NowView::for_test("volt", wf_relic::Squad::RadiantShare);
        let text = drawn(&mut app, Tab::Now);
        for expected in ["Volt Prime Systems", "Run Axi A1 Radiant", "refine one first", "Copy squad invite"] {
            assert!(text.contains(expected), "no {expected:?} in\n{text}");
        }
    }

    /// How far right the Home tab's text goes in a window `width` wide.
    fn home_right_edge(app: &mut BrowseApp, width: f32) -> (f32, String) {
        fn widest(shape: &egui::Shape, edge: &mut (f32, String)) {
            match shape {
                egui::Shape::Text(text) if text.visual_bounding_rect().right() > edge.0 => {
                    *edge = (text.visual_bounding_rect().right(), text.galley.text().to_string());
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| widest(s, edge)),
                _ => {}
            }
        }
        app.tab = Tab::Home;
        let ctx = egui::Context::default();
        let mut edge = (0.0, String::new());
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 2000.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.show_tab(ui));
            output.textures_delta.clear();
            edge = (0.0, String::new());
            output.shapes.iter().for_each(|s| widest(&s.shape, &mut edge));
        }
        edge
    }

    #[test]
    fn long_errors_stay_inside_the_window() {
        let rt = idle_runtime();
        let mut app = app(&rt, known_mastery());
        let error = "scanned the game but found no session marker, make sure you are logged in. ".repeat(4);
        let scan = scan_progress_steps();
        apply_scan_stage(&scan, wf_mem::ScanStage::FindingGame);
        apply_scan_stage(&scan, wf_mem::ScanStage::ReadingMemory { pid: 4242 });
        scan.fail_current(error.clone());
        scan.finish();
        *app.scan_progress.lock().unwrap() = Some(scan);
        app.settings_status = error;
        // The window's default and smallest widths.
        for width in [1040.0, 760.0] {
            let (edge, text) = home_right_edge(&mut app, width);
            assert!(edge <= width, "text goes to {edge} of {width}: {text}");
        }
    }

    #[test]
    fn unknown_mastery_is_said_and_never_shown_as_unmastered() {
        let rt = idle_runtime();
        let unknown = Mastery {
            set: Arc::new(MasterySet::unknown("the profile is down")),
            account: Some("someone".to_string()),
        };
        let mut app = app(&rt, unknown);
        for tab in [Tab::Primes, Tab::Mastery, Tab::Relics, Tab::BuyOrFarm, Tab::Sell, Tab::Farm, Tab::Ducats] {
            let text = drawn(&mut app, tab);
            assert!(text.contains("mastery is unknown: the profile is down"), "{}\n{text}", tab.label());
        }
        assert!(drawn(&mut app, Tab::Mastery).contains("? / 2 mastered"));
        assert!(!drawn(&mut app, Tab::Rivens).contains("mastery is unknown"));
    }

    #[test]
    fn a_price_that_arrives_shows_up_without_a_reload() {
        let rt = idle_runtime();
        let mut app = app(&rt, known_mastery());
        lock_loaded(&app.loaded).as_mut().unwrap().live.part_targets =
            vec![("Ash Prime Systems Blueprint".to_string(), "ash_prime_systems".to_string())];
        assert!(drawn(&mut app, Tab::Ducats).contains('…'));
        app.part_prices = LazyPrices::of(&[("Ash Prime Systems Blueprint", Some(37))]);
        assert!(drawn(&mut app, Tab::Ducats).contains("37p"));
    }
}

//! `wf-browse` — warframe-lite's window. It opens on the Now tab, which says
//! what to run, finish and sell; the other tabs have everything: which primes
//! you've mastered, which Owned relics can still get you there, which are
//! worth selling instead of cracking, and which owned relic's crack has the
//! best odds of a valuable already-mastered part to sell.
//!
//! Read-only for the *values* the OCR scan of the in-game Void Relics screen
//! produces (via `wf-lite overlay`) — the only source of Owned relic counts
//! (see ADR-0001, ADR-0003). The Relics tab's and Settings' delete actions are a narrow
//! exception (delete-only, user-initiated, see ADR-0010), for entries the
//! scanner itself can never observe as depleted.
//!
//! [`run`] is what `wf-lite`'s `browse` subcommand calls. `wf-lite` sets up
//! `tracing`; this crate only logs to it.
//!
//! The catalogues are loaded once, but never block the window from opening:
//! [`run`] shows it immediately and runs [`load_data`] on a background task, so every tab that depends on it
//! shows the load's step list until it lands, each step naming whether it reads
//! a local file or which website it asks (see [`progress`]). The list stays
//! under the Settings tab's "Data sources" afterwards.
//!
//! Inventory, mastery and open Fissures refresh independently after startup.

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
    now::*, parts::*, primes::*, relics::*, rivens::*, settings::*,
};
use theme::*;
use wf_data::config::Config;
use wf_data::market::PriceSummary;
use wf_data::worldstate::Fissure;
use wf_relic::{
    DecodedRiven, EquipmentCategory, ItemIndex, MasteryEntry, MasterySet, OwnedInventory, OwnedParts, OwnedRivens,
    PartMarketInfo, PartQuantities, PrimePart, RelicIndex, RelicInfo, RivenTypeVerdict, RivenVerdict, CATEGORY_ORDER,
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
/// read — see [`BrowseApp::sync_external_config`].
fn config_modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Open the browse window, on its Settings tab if `open_settings`, and run its
/// event loop until closed. Must be called from within a tokio runtime, which its
/// background loading runs on.
pub fn run(open_settings: bool, activation: tokio::net::UnixDatagram) -> eframe::Result<()> {
    let config_path = Config::default_path().unwrap_or_else(|_| PathBuf::from("config.toml"));
    let config = Config::load(&config_path).unwrap_or_default();
    config.recommendations.apply();

    let rt_handle = tokio::runtime::Handle::current();
    let loaded: Arc<Mutex<Option<Loaded>>> = Arc::new(Mutex::new(None));
    let wishlist = wf_relic::wishlist::load();
    // For fetches started by the tabs; `load_data` has its own.
    let client = wf_data::http_client();
    let market_platform = config.market_platform.clone();
    let riven_market =
        wf_data::riven_market::RivenMarketClient::new(client.clone(), market_platform.clone());
    // Loading runs in the background, so that the window opens at once. It has a
    // copy of the config from before any change made in the Settings tab.
    let settings_config = config.clone();
    let scan_notify = Arc::new(tokio::sync::Notify::new());
    // The startup load's and the latest Scan Memory's step lists (see
    // `progress`): written by the background tasks, rendered by the UI.
    let load_progress = startup_progress();
    let scan_progress: SharedScanProgress = Arc::new(Mutex::new(None));
    // The account id as the Settings tab has it, so the browser can read a new account's
    // mastery as soon as one is set.
    let (account, account_changes) = tokio::sync::watch::channel(config.account_id.clone());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("warframe-lite browse")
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
            rt_handle.spawn(watch_activation(activation, cc.egui_ctx.clone()));
            rt_handle.spawn(load_and_poll(
                loaded.clone(),
                config,
                account_changes,
                scan_notify.clone(),
                load_progress.clone(),
                scan_progress.clone(),
                cc.egui_ctx.clone(),
            ));
            Ok(Box::new(BrowseApp::new(
                if open_settings { Tab::Settings } else { Tab::Now },
                loaded,
                wishlist,
                rt_handle,
                client,
                market_platform,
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

/// Lazily fetched platinum prices (ADR-0012), shared by every tab that shows
/// them.
type LazyPrices = LazyMap<u32>;

/// Lazily fetched Riven Verdicts by `weapon_unique_name` (ADR-0020). Only the
/// Rivens tab reads them.
type LazyVerdicts = LazyMap<RivenTypeVerdict>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tab {
    Now,
    Primes,
    Relics,
    Parts,
    Rivens,
    Settings,
}

const TABS: [Tab; 6] = [Tab::Now, Tab::Primes, Tab::Relics, Tab::Parts, Tab::Rivens, Tab::Settings];

impl Tab {
    /// Whether the tab goes by what's mastered without saying so itself when
    /// that is unknown.
    fn uses_mastery(self) -> bool {
        matches!(self, Tab::Primes | Tab::Relics | Tab::Parts)
    }
}

/// "Relics scanned 5m ago", and how old the oldest count is if it's older.
fn scanned_str(range: Option<(Duration, Duration)>) -> String {
    let Some((newest, oldest)) = range else { return "No relics scanned yet".to_string() };
    let (newest, oldest) = (wf_data::cache::format_age(newest), wf_data::cache::format_age(oldest));
    if newest == oldest {
        format!("Relics scanned {newest}")
    } else {
        format!("Relics scanned {newest}, the oldest {oldest}")
    }
}

struct BrowseApp {
    tab: Tab,
    now: NowView,
    primes: PrimesView,
    relics: RelicsView,
    parts: PartsView,
    rivens: RivensView,
    /// Must be ticked before all scanned relics can be deleted (ADR-0010).
    reset_confirm: bool,
    /// Whether Settings shows the overlay placement, which a running overlay
    /// then previews.
    placement_open: bool,
    /// Populated and kept current by [`load_and_poll`].
    loaded: Arc<Mutex<Option<Loaded>>>,
    /// The hand-curated equipment wishlist, loaded once at launch and
    /// written back to `wishlist.json` on every mark/unmark (ADR-0004). No
    /// polling: this window is the only writer.
    wishlist: wf_relic::Wishlist,
    /// Relics' prices, by market slug.
    relic_prices: LazyPrices,
    /// Sets' prices, by built Prime.
    set_prices: LazyPrices,
    /// Relic rewards' prices, by reward name.
    reward_prices: LazyPrices,
    /// Prime parts' prices, by [`wf_relic::reward_label`].
    part_prices: LazyPrices,
    /// The best buyer's offer by market slug, filled by every price fetch.
    offers: LazyPrices,
    /// For fetches started from the UI thread.
    rt_handle: tokio::runtime::Handle,
    client: reqwest::Client,
    market_platform: String,
    /// The Settings section's own long-lived, mutable `Config` — cloned from
    /// the launch-time config before it was moved into `load_and_poll` (see
    /// `run`'s docs). A change here does not
    /// retroactively affect the background loader/poller's own copy.
    config: Config,
    config_path: PathBuf,
    /// Tells [`load_and_poll`] when `config`'s account id changes.
    account: tokio::sync::watch::Sender<Option<String>>,
    /// Editable text buffer for the Settings section's account id field —
    /// doubles as the Settings tab's "account set?" readout (#72), same as
    /// `SettingsApp::account_id`.
    account_id: String,
    /// `config_path`'s modification time as of the last
    /// [`Self::sync_external_config`] check — a change means something
    /// outside this window (`wf-lite set-account`/`detect-account`, the
    /// tray's "Detect account id") rewrote the config.
    config_mtime: Option<std::time::SystemTime>,
    /// The Settings section's own status line (Save/Detect/Copy feedback) —
    /// named distinctly from `scan_status` (the Settings tab's Scan Memory
    /// result) so the two are never confused.
    settings_status: String,
    /// Whether a Scan Memory task is currently in flight. UI-thread-only
    /// (not shared with the spawned task): set on click, cleared once
    /// `settings_tab` observes `scan_status` land a fresh result.
    scanning: bool,
    /// The Settings tab's Scan Memory result (#72), written by a task spawned on
    /// `rt_handle` and read every frame `settings_tab` renders. `Ok(summary
    /// text)` on success, `Err(display text)` on failure — every `wf_mem`
    /// error propagates via its own `Display` verbatim (e.g. the exact
    /// `sudo setcap cap_sys_ptrace=+ep <path>` hint), never reworded here.
    scan_status: Arc<Mutex<Option<Result<String, String>>>>,
    /// Whether the last `demo-on` we sent actually landed (see
    /// [`Self::sync_demo_mode`]) — drives the Settings tab's drag-to-place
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
    /// (ADR-0020, mirrors `relic_prices` above) —
    /// see [`lazy`]. Not shared with `load_and_poll`: nothing
    /// outside this tab's own render ever reads a Verdict.
    riven_verdicts: LazyVerdicts,
    riven_market: wf_data::riven_market::RivenMarketClient,
    /// The Rivens tab's bulk historical-price-stats prefetch (see
    /// [`RivenBulkStatsState`]) — a single whole-dataset fetch, triggered
    /// once per session on first view of the tab, unlike the per-weapon
    /// [`LazyVerdicts`] above. Drives the tab's Price sort and Useless
    /// filter, plus the header's placeholder price estimate ahead of the
    /// live Verdict resolving.
    riven_bulk_stats: Arc<Mutex<RivenBulkStatsState>>,
    /// Wake the inventory reader as soon as a scan finishes.
    scan_notify: Arc<tokio::sync::Notify>,
    /// The startup data load's step list (see [`load_data`]) — shown in
    /// place of a bare "Loading…" and kept on the Settings tab afterwards.
    load_progress: Progress,
    /// The latest Scan Memory run's step list, if one has run this session.
    scan_progress: SharedScanProgress,
}

impl BrowseApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        tab: Tab,
        loaded: Arc<Mutex<Option<Loaded>>>,
        wishlist: wf_relic::Wishlist,
        rt_handle: tokio::runtime::Handle,
        client: reqwest::Client,
        market_platform: String,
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
            tab,
            now: NowView::default(),
            primes: PrimesView::default(),
            relics: RelicsView::default(),
            parts: PartsView::default(),
            rivens: RivensView::default(),
            reset_confirm: false,
            placement_open: false,
            loaded,
            wishlist,
            relic_prices: LazyPrices::default(),
            set_prices: LazyPrices::default(),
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
        self.ensure_prices(needed, map, wf_relic::BROWSE_TTL);
    }

    fn ensure_relic_prices(&self, needed: Vec<(String, String)>) {
        self.ensure_prices(needed, &self.relic_prices, wf_relic::SIX_HOURS);
    }

    fn ensure_prices(&self, needed: Vec<(String, String)>, map: &LazyPrices, ttl: Duration) {
        let (client, platform) = (self.client.clone(), self.market_platform.clone());
        let offers = self.offers.clone();
        map.ensure(&self.rt_handle, needed, |due, landing| async move {
            let cache = wf_relic::price_cache(&platform);
            for (key, slug) in &due {
                if let Some(price) = cache.get(slug) {
                    landing.preview(key, price.value.lowest_sell);
                    offers.put(slug, price.value.highest_buy);
                }
            }
            let market = wf_data::market::MarketClient::new(client, platform);
            let lookup = price_lookup(&cache, &market, ttl);
            lazy::fetch_batch(due, lookup, |key, slug, plat, status| {
                let remaining = cache.get(slug).map_or(ttl, |price| {
                    offers.put(slug, price.value.highest_buy);
                    wf_relic::price_ttl(&price.value, ttl).saturating_sub(price.age())
                });
                landing.land(key, plat, status, remaining);
            })
            .await;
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
            Tab::Relics => self.relics_tab(ui),
            Tab::Parts => self.parts_tab(ui),
            Tab::Rivens => self.rivens_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        }
    }
}

fn activation_id() -> egui::Id {
    egui::Id::unique("window-activation")
}

fn activated_tab(ctx: &egui::Context, current: Tab) -> Tab {
    match ctx.data_mut(|data| data.remove_temp::<bool>(activation_id())) {
        Some(true) => Tab::Settings,
        Some(false) if current == Tab::Settings => Tab::Now,
        _ => current,
    }
}

async fn watch_activation(socket: tokio::net::UnixDatagram, ctx: egui::Context) {
    let mut buf = [0; 2];
    loop {
        match socket.recv(&mut buf).await {
            Ok(1) if buf[0] <= 1 => {
                ctx.data_mut(|data| data.insert_temp(activation_id(), buf[0] == 1));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ctx.request_repaint();
            }
            Ok(_) => continue,
            Err(e) => {
                tracing::warn!("window activation failed: {e}");
                break;
            }
        }
    }
}

impl eframe::App for BrowseApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Without any input, repaint often enough to show what the background
        // tasks bring in.
        let prices = [&self.relic_prices, &self.set_prices, &self.reward_prices, &self.part_prices];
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

        self.tab = activated_tab(ui.ctx(), self.tab);
        self.sync_demo_mode(ui.ctx());
        self.sync_external_config();
        self.account.send_if_modified(|current| {
            let changed = *current != self.config.account_id;
            if changed {
                current.clone_from(&self.config.account_id);
            }
            changed
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let scanned = lock_loaded(&self.loaded).as_ref().map(|l| scanned_str(l.live.owned_age_range));
            ui.horizontal(|ui| {
                for tab in TABS {
                    // Not `strong`: that has the color of the selected tab.
                    let label = egui::RichText::new(format!("{tab:?}")).size(16.0);
                    ui.selectable_value(&mut self.tab, tab, label);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(scanned) = scanned {
                        ui.weak(scanned);
                    }
                });
            });
            ui.separator();

            self.show_tab(ui);
        });
    }

    /// End a preview on the overlay at once; without this it would last until its
    /// lease runs out.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.demo_active {
            let _ = wf_data::config::control::send(&wf_data::config::control::Command::DemoOff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn repeated_window_launches_select_settings_or_keep_the_current_browse_tab() {
        let ctx = egui::Context::default();
        let (sender, receiver) = tokio::net::UnixDatagram::pair().unwrap();
        let task = tokio::spawn(watch_activation(receiver, ctx.clone()));
        for (command, current, expected) in [
            (1, Tab::Relics, Tab::Settings),
            (0, Tab::Settings, Tab::Now),
            (0, Tab::Parts, Tab::Parts),
        ] {
            sender.send(&[command]).await.unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while ctx.data(|d| d.get_temp::<bool>(activation_id())).is_none() {
                    tokio::task::yield_now().await;
                }
            }).await.unwrap();
            assert_eq!(activated_tab(&ctx, current), expected);
            assert_eq!(activated_tab(&ctx, Tab::Primes), Tab::Primes);
        }
        task.abort();
    }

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
        wf_relic::apply_confirmed_count(&mut owned, "Axi A1", wf_relic::Refinement::Intact, 5, wf_relic::Source::MemScan);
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
            &StaticData { index: &index, mastery: &mastery.set, quantities: &quantities },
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
            vaulted_slugs: Arc::default(),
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
            Tab::Now,
            Arc::new(Mutex::new(Some(loaded(mastery)))),
            wf_relic::Wishlist::new(),
            rt.handle().clone(),
            client.clone(),
            "pc".to_string(),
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
        for (tab, expected) in [
            (Tab::Now, "Run Axi A1 Intact"),
            (Tab::Primes, "Missing Systems"),
            (Tab::Relics, "Run for mastery"),
            (Tab::Parts, "Ash Prime Systems"),
            (Tab::Rivens, "Acrid"),
            (Tab::Settings, "Scan Memory"),
        ] {
            let text = drawn(&mut app, tab);
            assert!(text.contains(expected), "{tab:?}: no {expected:?} in\n{text}");
            assert!(!text.contains("mastery is unknown"), "{tab:?}");
        }
    }

    #[test]
    fn a_relic_looked_up_shows_its_drops_and_what_was_scanned() {
        let rt = idle_runtime();
        let mut app = app(&rt, known_mastery());
        app.relics.look_up("Axi A1");
        let text = drawn(&mut app, Tab::Relics);
        for expected in ["Volt Prime Systems Blueprint", "you need this", "Void Trace advisor", "Extra traces", "5 Intact, scanned", "I have none left"] {
            assert!(text.contains(expected), "no {expected:?} in\n{text}");
        }
    }

    #[test]
    fn the_age_of_a_scan_is_said_once_unless_counts_differ() {
        let (minute, day) = (Duration::from_secs(60), Duration::from_secs(86_400));
        assert_eq!(scanned_str(None), "No relics scanned yet");
        assert_eq!(scanned_str(Some((minute, minute))), "Relics scanned 1m ago");
        assert_eq!(scanned_str(Some((minute, day))), "Relics scanned 1m ago, the oldest 1d ago");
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

    /// How far right the Settings tab's text goes in a window `width` wide.
    fn settings_right_edge(app: &mut BrowseApp, width: f32) -> (f32, String) {
        fn widest(shape: &egui::Shape, edge: &mut (f32, String)) {
            match shape {
                egui::Shape::Text(text) if text.visual_bounding_rect().right() > edge.0 => {
                    *edge = (text.visual_bounding_rect().right(), text.galley.text().to_string());
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| widest(s, edge)),
                _ => {}
            }
        }
        app.tab = Tab::Settings;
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
            let (edge, text) = settings_right_edge(&mut app, width);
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
        for tab in [Tab::Primes, Tab::Relics, Tab::Parts] {
            let text = drawn(&mut app, tab);
            assert!(text.contains("mastery is unknown: the profile is down"), "{tab:?}\n{text}");
        }
        assert!(drawn(&mut app, Tab::Primes).contains("? / 2 mastered"));
        assert!(!drawn(&mut app, Tab::Rivens).contains("mastery is unknown"));
    }

    #[test]
    fn a_price_that_arrives_shows_up_without_a_reload() {
        let rt = idle_runtime();
        let mut app = app(&rt, known_mastery());
        let ash = PrimePart { prime: "Ash Prime".to_string(), part: "Systems".to_string() };
        lock_loaded(&app.loaded).as_mut().unwrap().item_slugs =
            Arc::new(HashMap::from([(ash, "ash_prime_systems".to_string())]));
        assert!(drawn(&mut app, Tab::Parts).contains('…'));
        app.part_prices = LazyPrices::of(&[("Ash Prime Systems Blueprint", Some(37))]);
        assert!(drawn(&mut app, Tab::Parts).contains("37p"));
    }
}

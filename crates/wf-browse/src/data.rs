//! Everything the tabs show, and the background task that loads and refreshes
//! it.

use crate::*;

pub(crate) const CATALOGUE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

pub(crate) const MASTERY_TTL: Duration = Duration::from_secs(24 * 3600);

/// How often the Relics & Plan, Sell, and Farm tabs' Owned relic counts and
/// active-Fissure flag refresh while the window stays open. Only these two (a
/// local file and a lightweight world-state fetch) are cheap enough to poll;
/// mastery, the relic catalogue, and Sell/Farm-tab prices are loaded once at
/// launch and never re-fetched on this timer. Matches the overlay's default
/// `fissure_refresh_secs` (issue #100) — Fissures change on the order of
/// minutes in-game, so the old fixed 15s bought no real freshness, just
/// extra load on warframestat.us.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Ceiling on the poll loop's failure backoff (see [`wf_data::poll::backoff_interval`]),
/// mirroring the overlay's `WORLDSTATE_RETRY_CAP`.
pub(crate) const POLL_RETRY_CAP: Duration = Duration::from_secs(600);

/// Jitter fraction applied to the poll interval (issue #100), so relaunch
/// clustering across independent installs doesn't line up into a
/// synchronized burst against warframestat.us.
pub(crate) const POLL_JITTER: f64 = 0.2;

/// Ceiling on the one-time random delay before `load_data`'s first network
/// call (issue #100) — see [`wf_data::poll::startup_delay`].
pub(crate) const STARTUP_JITTER_MAX: Duration = Duration::from_secs(3);

/// Launch-time-resolved market prices for the Sell tab (relic slug → plat),
/// the Farm tab (mastered reward name → plat), each unmastered built Prime's
/// Set (built prime name → plat), and the Ducats tab (owned Prime Part's
/// [`wf_relic::reward_label`] → plat). Bundled because all four are fetched
/// once in [`load_data`] and travel together everywhere after —
/// [`LoadedData`], [`Live::compute`], and [`poll`] all need them at once.
pub(crate) struct Prices {
    pub(crate) sell: HashMap<String, Option<u32>>,
    pub(crate) farm: HashMap<String, Option<u32>>,
    pub(crate) set: HashMap<String, Option<u32>>,
    pub(crate) ducats: HashMap<String, Option<u32>>,
}

/// The Relics & Plan / Sell / Farm tabs' data — refreshed periodically by
/// [`poll`] while the window is open, independent of the launch-time
/// [`LoadedData`].
pub(crate) struct Live {
    /// `None` when no relics have been scanned yet.
    pub(crate) plans: Option<Vec<PrimePlan>>,
    /// `None` when no relics have been scanned yet.
    pub(crate) sell_picks: Option<Vec<RelicPick>>,
    /// `None` when no relics have been scanned yet.
    pub(crate) farm_picks: Option<Vec<FarmPick>>,
    /// The Buy-or-Farm tab's full-BOM view — always populated (driven by
    /// `PartQuantities`/mastery, not owned-relic evidence), unlike the other
    /// three fields above.
    pub(crate) bom_plans: Vec<wf_relic::BomPlan>,
    /// Freshest and stalest Intact scan ages `(newest, oldest)`, for the summary
    /// line; `None` when nothing has been scanned.
    pub(crate) owned_age_range: Option<(Duration, Duration)>,
    /// Per-relic-code Intact scan age, for the per-relic freshness markers.
    pub(crate) ages: HashMap<String, Duration>,
    pub(crate) active_tiers: HashSet<String>,
    /// The scanned owned-Prime-Part set, for the Mastery tab's part-level
    /// owned/need cell — refreshed on the same poll cadence as every other
    /// scan-derived field here, unlike the launch-time-only [`Loaded::quantities`].
    pub(crate) owned_parts: OwnedParts,
    /// The Ducats tab's ducat-efficiency ranking of every owned Prime Part —
    /// recomputed each poll tick against the same launch-time `Prices::ducats`
    /// (a newly-scanned part's ducat value shows immediately since
    /// `part_market` is catalogue-wide, but its plat price waits for the next
    /// launch, same as every other owned-driven price in this app).
    pub(crate) ducat_picks: Vec<wf_relic::DucatPick>,
    /// Market slugs of every relic with Confirmed *or* Seen evidence (see
    /// [`wf_relic::owned_evidence`]) — the lazy relic-price fetch's target
    /// set for the Relics & Plan and Sell tabs (see ADR-0012). Unlike
    /// `sell_picks`'/`mastery_plan`'s own filtering, this is not
    /// Confirmed-only: a Seen-only relic is displayed in the Relics & Plan
    /// tab (see [`wf_relic::RelicEvidence::SeenOnly`] at its render site) and
    /// so needs a price fetched for it too, even though it never earns a
    /// sellable count from `owned_counts()`.
    pub(crate) priceable_relic_slugs: Vec<String>,
    /// Every unmastered Prime — the lazy Set-price fetch's target set for the
    /// Relics & Plan and Buy or Farm tabs (see ADR-0012). Ownership-
    /// independent, like [`wf_relic::buy_or_farm_plan`]'s own use of the same
    /// set: it's driven by `PartQuantities`/mastery, not owned-relic
    /// evidence.
    pub(crate) unmastered_primes: Vec<String>,
    /// The Rivens tab's data, grouped by owned weapon — recomputed each poll
    /// tick from the latest owned-riven scan. Each group's Verdict is *not*
    /// carried here (ADR-0020): it's fetched lazily and read
    /// straight from [`LazyVerdicts`] at render time (see
    /// [`BrowseApp::rivens_tab`]), the same reason `Live::compute`'s
    /// snapshot of `LazyPrices` isn't baked into `PrimePlan`/`RelicPick`
    /// either — reading the map directly means a just-landed Verdict shows
    /// the frame it lands, not up to [`POLL_INTERVAL`] later.
    pub(crate) riven_groups: Vec<RivenGroup>,
}

/// Launch-time [`load_data`] plus the first [`Live::compute`] derived from
/// it, gated behind `None` until the background load ([`load_and_poll`])
/// finishes — every tab that needs either renders a "Loading…" placeholder
/// until then instead of `main` blocking the window from opening on it.
pub(crate) struct Loaded {
    pub(crate) mastery_rows: Vec<MasteryEntry>,
    pub(crate) live: Live,
    /// Shared with the background poller ([`poll`]) rather than cloned — build
    /// quantities never change after launch, and the Mastery tab's wishlist
    /// checkboxes need every part label per prime ([`PartQuantities::parts_for`]).
    pub(crate) quantities: Arc<PartQuantities>,
    /// Vaulted status + ducat value per Prime Part, for the Mastery tab's
    /// tree — resolved once at launch (see [`wf_relic::part_market_info`]),
    /// shared with the poller for the same reason as `quantities`.
    pub(crate) part_market: Arc<HashMap<PrimePart, PartMarketInfo>>,
    /// The whole relic catalogue, for the Relics EV tab's era → code tree
    /// (unlike every other tab, which only ever shows *owned* relics). Shared
    /// with the poller, which also holds it for `Live::compute`.
    pub(crate) index: Arc<RelicIndex>,
    /// The item catalogue, for the Relics EV tab's on-demand ducat-value and
    /// market-slug lookups (see `BrowseApp::spawn_relic_price_fetch`).
    pub(crate) item_index: Arc<ItemIndex>,
    /// warframe.market's riven-eligible weapon catalogue, `game_ref` (=
    /// [`DecodedRiven::weapon_unique_name`]) → market slug — for the Rivens
    /// tab's lazy Verdict fetch target set (see
    /// [`riven_verdict_targets`]/ADR-0020). Small (~400 entries) and fetched
    /// fresh each launch rather than disk-cached (see [`load_data`]), same as
    /// `active_tiers`'s worldstate fetch; kept here (not re-fetched lazily
    /// itself) since it isn't the endpoint ADR-0020 rate-limits.
    pub(crate) riven_slug_by_weapon: Arc<HashMap<String, String>>,
}

/// Lock `m`, recovering the guard even if a previous holder panicked while
/// holding it (rather than poisoning every future frame's render) — neither
/// `Live`'s derivation nor the initial load should panic, but a
/// stale-but-working UI beats a permanent crash-loop if either ever does.
pub(crate) fn lock_loaded(m: &Mutex<Option<Loaded>>) -> std::sync::MutexGuard<'_, Option<Loaded>> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The catalogue-side inputs [`Live::compute`] derives every tab from that
/// stay fixed after launch (see [`Loaded`]'s docs) — bundled so `compute`
/// takes one reference instead of growing an argument per catalogue lookup
/// (clippy's `too_many_arguments`).
#[derive(Clone, Copy)]
pub(crate) struct StaticData<'a> {
    pub(crate) index: &'a RelicIndex,
    pub(crate) mastery: &'a MasterySet,
    pub(crate) quantities: &'a PartQuantities,
    pub(crate) part_market: &'a HashMap<PrimePart, PartMarketInfo>,
}

impl Live {
    /// Derive the live view from a fresh Owned relic read + active-Fissure
    /// set, against the launch-time relic catalogue/mastery/prices (which
    /// never change after launch).
    pub(crate) fn compute(
        owned: Option<&wf_cache::Stamped<wf_relic::OwnedRelics>>,
        owned_parts: &OwnedParts,
        owned_rivens: &OwnedRivens,
        static_data: &StaticData,
        prices: &Prices,
        active_tiers: HashSet<String>,
    ) -> Self {
        let StaticData { index, mastery, quantities, part_market } = *static_data;
        // sell_picks/farm_picks only rank relics with a confirmed count;
        // mastery_plan additionally surfaces seen-but-unconfirmed relics via
        // the richer evidence map (see wf_relic::owned_evidence).
        let counts = owned.map(|o| wf_relic::owned_counts(&o.value));
        let evidence = owned.map(|o| wf_relic::owned_evidence(&o.value));
        let ctx = wf_relic::RelicContext { index, mastery, quantities, owned_parts };
        // mastery_plan/sell_picks/farm_picks already rank their output.
        let plans = evidence
            .as_ref()
            .map(|e| wf_relic::mastery_plan(e, &prices.sell, &prices.set, &ctx));
        let sell_picks = counts.as_ref().map(|c| wf_relic::sell_picks(c, &prices.sell, &ctx));
        let farm_picks = counts.as_ref().map(|c| wf_relic::farm_picks(c, &prices.farm, index, mastery));
        let bom_plans = wf_relic::buy_or_farm_plan(
            &prices.sell,
            &prices.set,
            index,
            mastery,
            quantities,
            owned_parts,
        );
        let owned_age_range = owned.and_then(|o| wf_relic::intact_age_range(&o.value));
        let ages = owned.map(|o| wf_relic::intact_ages(&o.value)).unwrap_or_default();
        let ducat_picks =
            wf_relic::ducat_picks(owned_parts, part_market, &prices.ducats, quantities, mastery);
        let priceable_relic_slugs: Vec<String> = evidence
            .as_ref()
            .map(|e| index.all().iter().filter(|r| e.contains_key(&r.display)).map(|r| r.slug()).collect())
            .unwrap_or_default();
        let unmastered_primes = wf_relic::unmastered_primes(quantities, mastery);
        let riven_groups = group_owned_rivens(owned_rivens);
        Self {
            plans,
            sell_picks,
            farm_picks,
            bom_plans,
            owned_age_range,
            ages,
            active_tiers,
            owned_parts: owned_parts.clone(),
            ducat_picks,
            priceable_relic_slugs,
            unmastered_primes,
            riven_groups,
        }
    }
}

/// Run [`load_data`] in the background and populate `loaded` the moment it's
/// ready — unblocking the Mastery/Relics & Plan/Buy or Farm/Sell/Farm tabs'
/// "Loading…" placeholder — then hand off into [`poll`]'s ongoing refresh
/// loop for as long as the window stays open.
pub(crate) async fn load_and_poll(
    loaded: Arc<Mutex<Option<Loaded>>>,
    config: Config,
    relic_prices: LazyPrices,
    set_prices: LazyPrices,
    scan_notify: Arc<tokio::sync::Notify>,
    load_progress: Progress,
    scan_progress: SharedScanProgress,
) {
    let LoadedData {
        index,
        mastery,
        quantities,
        owned,
        owned_parts,
        owned_rivens,
        active_tiers,
        mut prices,
        part_market,
        item_index,
        riven_slug_by_weapon,
    } = load_data(&config, &load_progress).await;
    let quantities = Arc::new(quantities);
    let part_market = Arc::new(part_market);
    let index = Arc::new(index);
    let item_index = Arc::new(item_index);
    let riven_slug_by_weapon = Arc::new(riven_slug_by_weapon);
    let mastery_rows = wf_relic::mastery_browser(&index, &mastery);
    let static_data =
        StaticData { index: &index, mastery: &mastery, quantities: &quantities, part_market: &part_market };
    // Empty at launch (see `load_data`'s docs) — populated once the Relics &
    // Plan/Sell/Buy or Farm tabs' lazy fetch (see ADR-0012) has landed
    // anything, which `poll`'s own snapshot below picks up on its next tick.
    prices.sell = relic_prices.snapshot();
    prices.set = set_prices.snapshot();
    let live = Live::compute(
        owned.as_ref(),
        &owned_parts,
        &owned_rivens,
        &static_data,
        &prices,
        active_tiers,
    );
    *lock_loaded(&loaded) = Some(Loaded {
        mastery_rows,
        live,
        quantities: quantities.clone(),
        part_market: part_market.clone(),
        index: index.clone(),
        item_index: item_index.clone(),
        riven_slug_by_weapon,
    });

    poll(PollArgs {
        loaded,
        index,
        mastery,
        quantities,
        part_market,
        prices,
        relic_prices,
        set_prices,
        platform: config.platform,
        scan_notify,
        scan_progress,
    })
    .await;
}

/// [`poll`]'s inputs, bundled to keep the function under clippy's
/// `too_many_arguments` threshold — each field is exactly one of
/// [`load_and_poll`]'s own locals, handed off unchanged for the rest of the
/// window's lifetime (only `prices.sell`/`.set` and `loaded` itself actually
/// change after that, via the lazy price maps and each poll tick's write).
pub(crate) struct PollArgs {
    pub(crate) loaded: Arc<Mutex<Option<Loaded>>>,
    pub(crate) index: Arc<RelicIndex>,
    pub(crate) mastery: MasterySet,
    pub(crate) quantities: Arc<PartQuantities>,
    pub(crate) part_market: Arc<HashMap<PrimePart, PartMarketInfo>>,
    pub(crate) prices: Prices,
    pub(crate) relic_prices: LazyPrices,
    pub(crate) set_prices: LazyPrices,
    pub(crate) platform: String,
    /// Signaled by [`BrowseApp::spawn_scan`] once a Scan Memory run has
    /// written fresh `owned-relics.json`/`owned-prime-parts.json`/
    /// `rivens.json` — wakes the loop below immediately instead of leaving
    /// the Rivens/Relics & Plan/Sell/Farm/Mastery tabs showing stale (often
    /// empty) data for up to [`POLL_INTERVAL`] after a scan completes.
    pub(crate) scan_notify: Arc<tokio::sync::Notify>,
    /// The latest Scan Memory's step list — its last step ("Refresh tabs")
    /// is this loop's to run and mark, on the tick `scan_notify` wakes.
    pub(crate) scan_progress: SharedScanProgress,
}

/// Re-read `owned-relics.json` and re-fetch world state every [`POLL_INTERVAL`]
/// (or immediately, if `scan_notify` fires sooner — see its docs), refreshing
/// `loaded`'s `live` field — the only two things cheap/fast-changing enough
/// to poll, plus a fresh snapshot of `relic_prices`/`set_prices` (see
/// ADR-0012) so a lazy fetch that lands between ticks shows up without
/// waiting on user interaction. The relic catalogue, mastery, and Farm/Ducats-
/// tab prices stay exactly as loaded at launch; only re-running the app
/// refreshes those.
pub(crate) async fn poll(args: PollArgs) {
    let PollArgs {
        loaded,
        index,
        mastery,
        quantities,
        part_market,
        mut prices,
        relic_prices,
        set_prices,
        platform,
        scan_notify,
        scan_progress,
    } = args;
    let client = wf_data::http_client();
    // Consecutive world-state fetch failures — backs off the poll cadence
    // instead of hammering a struggling warframestat.us at a fixed interval
    // forever (issue #100; mirrors the overlay's own worldstate refresh loop
    // in `src/main.rs`).
    let mut consecutive_failures: u32 = 0;
    loop {
        let interval = wf_data::poll::jitter(
            wf_data::poll::backoff_interval(POLL_INTERVAL, consecutive_failures, POLL_RETRY_CAP),
            POLL_JITTER,
        );
        let woken_by_scan = tokio::select! {
            () = tokio::time::sleep(interval) => false,
            () = scan_notify.notified() => true,
        };
        // The scan's own "Refresh tabs" step, run by this tick.
        let scan_step = woken_by_scan
            .then(|| scan_progress.lock().unwrap_or_else(|p| p.into_inner()).clone())
            .flatten();
        if let Some(p) = &scan_step {
            p.start(scan_step::REFRESH);
        }
        let inventory = OwnedInventory::open();
        let (owned, owned_parts, owned_rivens) = (inventory.relics(), inventory.parts(), inventory.rivens());
        let active_tiers = match wf_data::worldstate::fetch(&client, &platform).await {
            Ok(ws) => {
                consecutive_failures = 0;
                ws.active_fissure_tiers()
            }
            Err(e) => {
                consecutive_failures += 1;
                tracing::warn!(
                    "worldstate refresh failed: {e:#} — backing off to {}s",
                    wf_data::poll::backoff_interval(POLL_INTERVAL, consecutive_failures, POLL_RETRY_CAP).as_secs()
                );
                HashSet::default()
            }
        };
        let static_data = StaticData {
            index: &index,
            mastery: &mastery,
            quantities: &quantities,
            part_market: &part_market,
        };
        prices.sell = relic_prices.snapshot();
        prices.set = set_prices.snapshot();
        let fresh = Live::compute(
            owned.as_ref(),
            &owned_parts,
            &owned_rivens,
            &static_data,
            &prices,
            active_tiers,
        );
        if let Some(l) = lock_loaded(&loaded).as_mut() {
            l.live = fresh;
        }
        if let Some(p) = scan_step {
            if consecutive_failures == 0 {
                p.done(scan_step::REFRESH, "tabs now show the new scan");
            } else {
                p.warn(scan_step::REFRESH, "tabs show the new scan; fissure refresh failed");
            }
            p.finish();
        }
    }
}

/// The startup load's steps, in order — indices into [`startup_progress`]'s
/// step list (see [`load_data`]).
pub(crate) mod startup_step {
    pub const DELAY: usize = 0;
    pub const RELICS: usize = 1;
    pub const QUANTITIES: usize = 2;
    pub const MASTERY: usize = 3;
    pub const OWNED: usize = 4;
    pub const FISSURES: usize = 5;
    pub const ITEMS: usize = 6;
    pub const FARM_PRICES: usize = 7;
    pub const PART_PRICES: usize = 8;
    pub const RIVEN_SLUGS: usize = 9;
}

/// A fresh step list for [`load_data`] — each step names where its data can
/// come from, so the player can see which steps touch the network and which
/// host they talk to.
pub(crate) fn startup_progress() -> Progress {
    Progress::new(
        "Startup data load",
        &[
            ("Short random delay", "none — spreads out requests when many installs start at once"),
            ("Relic drop tables", "local cache (weekly), else WFCD on raw.githubusercontent.com"),
            ("Prime Part build quantities", "local cache (weekly), else WFCD on raw.githubusercontent.com"),
            ("Mastery for your account", "local cache (daily), else DE's profile API (api.warframe.com)"),
            ("Your owned relics, parts & rivens", "local files in ~/.cache/warframe-lite (from scans)"),
            ("Active fissures", "api.warframestat.us"),
            ("Item catalogue", "local cache (weekly), else api.warframe.market"),
            ("Prices for owned relics' rewards", "local price cache (30 min), else api.warframe.market"),
            ("Prices for your owned Prime Parts", "local price cache (30 min), else api.warframe.market"),
            ("Riven weapon list", "local cache (weekly), else api.warframe.market"),
        ],
    )
}

/// How many of `slugs` already have a price fresh enough to skip the network
/// (see [`wf_relic::PriceOpts::fresh_ttl`]).
pub(crate) fn count_fresh_prices<'a>(cache: &wf_relic::PriceCache, slugs: impl Iterator<Item = &'a str>) -> usize {
    let ttl = wf_relic::PriceOpts::default().fresh_ttl;
    slugs.filter(|slug| cache.get(slug).is_some_and(|s| s.age() < ttl)).count()
}

/// End a price-batch step with how many prices came from the cache vs.
/// warframe.market, and how many failed.
pub(crate) fn progress_prices(
    progress: &Progress,
    step: usize,
    total: usize,
    fresh: usize,
    fetched: &HashMap<String, (Option<u32>, wf_relic::FetchStatus)>,
) {
    if total == 0 {
        progress.done(step, "nothing to price");
        return;
    }
    let failed = fetched.values().filter(|(_, st)| *st == wf_relic::FetchStatus::Failed).count();
    let detail = format!(
        "{total} items — {fresh} from cache, {} requested from api.warframe.market{}",
        total.saturating_sub(fresh),
        if failed > 0 { format!(", {failed} failed") } else { String::new() }
    );
    if failed > 0 {
        progress.warn(step, detail);
    } else {
        progress.done(step, detail);
    }
}

/// Data loaded once at launch: the relic catalogue, the player's mastered set,
/// Prime Part build quantities, their scanned Owned relic counts (if any),
/// their scanned owned-Prime-Part counts (if any), which relic tiers
/// currently have an active Fissure, and — for owned relics only — each
/// already-mastered reward's resolved part price. Relic-level sell prices and
/// Set prices are *not* included (`prices.sell`/`.set` start empty); those
/// are fetched lazily per [`LazyPrices`] instead (see ADR-0012).
pub(crate) struct LoadedData {
    pub(crate) index: RelicIndex,
    pub(crate) mastery: MasterySet,
    pub(crate) quantities: PartQuantities,
    pub(crate) owned: Option<wf_cache::Stamped<wf_relic::OwnedRelics>>,
    pub(crate) owned_parts: OwnedParts,
    /// Every decoded Unveiled riven from the last mem-scan (`rivens.json`),
    /// if any — see [`wf_relic::owned_rivens`].
    pub(crate) owned_rivens: OwnedRivens,
    pub(crate) active_tiers: HashSet<String>,
    pub(crate) prices: Prices,
    /// Vaulted status + ducat value per Prime Part, resolved once against the
    /// item catalogue for the Mastery tab's tree — see
    /// [`wf_relic::part_market_info`].
    pub(crate) part_market: HashMap<PrimePart, PartMarketInfo>,
    /// The item catalogue, kept (rather than dropped after `load_data`'s own
    /// pricing lookups) for the Relics EV tab's on-demand ducat/market-slug
    /// lookups.
    pub(crate) item_index: ItemIndex,
    /// warframe.market's riven-eligible weapon catalogue slug map — see
    /// [`Loaded::riven_slug_by_weapon`]'s doc for why this stays eager while
    /// the Verdict fetch itself (ADR-0020) doesn't.
    pub(crate) riven_slug_by_weapon: HashMap<String, String>,
}

/// Price every `(key, slug)` pair through `cache`, calling
/// `on_progress(finished, total)` as each is settled.
pub(crate) async fn fetch_prices(
    inputs: Vec<(String, String)>,
    cache: &wf_relic::PriceCache,
    market: &wf_data::market::MarketClient,
    on_progress: &(dyn Fn(usize, usize) + Send + Sync),
) -> HashMap<String, (Option<u32>, wf_relic::FetchStatus)> {
    let total = inputs.len();
    let mut resolved = HashMap::new();
    lazy::fetch_batch(inputs, price_lookup(cache, market), |key, plat, status| {
        resolved.insert(key.to_string(), (plat, status));
        on_progress(resolved.len(), total);
    })
    .await;
    resolved
}

/// A [`lazy::fetch_batch`] lookup for the platinum price of a market slug.
pub(crate) fn price_lookup<'a>(
    cache: &'a wf_relic::PriceCache,
    market: &'a wf_data::market::MarketClient,
) -> impl Fn(String) -> futures::future::BoxFuture<'a, (Option<u32>, wf_relic::FetchStatus)> {
    move |slug| {
        Box::pin(async move {
            wf_relic::cached_plat_status(cache, market, &slug, wf_relic::PriceOpts::default()).await
        })
    }
}

/// Load the relic catalogue, the player's mastered set, their scanned Owned
/// relic counts, active Fissure tiers, and (once, up front) mastered-reward
/// part prices for every owned relic (Farm tab) and every owned Prime Part
/// (Ducats tab) — falling back to empty values on failure rather than
/// blocking the GUI from opening at all. Relic-level sell prices and Set
/// prices are fetched lazily instead (see ADR-0012), so `prices.sell`/`.set`
/// on the returned [`LoadedData`] always start empty.
pub(crate) async fn load_data(config: &Config, progress: &Progress) -> LoadedData {
    use startup_step as st;
    // A small random delay before the very first network call (issue #100):
    // many independent installs launching around the same real-world moment
    // (a patch drop, a scheduled restart), or all waking up to a
    // cache-format bump that invalidates every cache at once, would
    // otherwise all fire their first request in the same instant. The
    // window already opens immediately with the startup step list (see
    // this module's docs), so a couple of extra seconds here is invisible.
    progress.start(st::DELAY);
    let delay = wf_data::poll::startup_delay(STARTUP_JITTER_MAX);
    tokio::time::sleep(delay).await;
    progress.done(st::DELAY, format!("waited {}", progress::format_took(delay)));

    let client = wf_data::http_client();

    progress.start(st::RELICS);
    let index = match RelicIndex::load_cached_with_origin(&client, CATALOGUE_TTL).await {
        Ok((index, origin)) => {
            progress.origin(st::RELICS, &origin, &format!("{} relics", index.all().len()));
            index
        }
        Err(e) => {
            tracing::warn!("relic catalogue load failed: {e:#}");
            progress.fail(st::RELICS, format!("{e:#}"));
            RelicIndex::new(Vec::new())
        }
    };

    progress.start(st::QUANTITIES);
    let quantities = match PartQuantities::load_cached_with_origin(&client, CATALOGUE_TTL).await {
        Ok((q, origin)) => {
            progress.origin(st::QUANTITIES, &origin, &format!("{} Primes", q.primes().len()));
            q
        }
        Err(e) => {
            tracing::warn!("part quantity load failed: {e:#}");
            progress.fail(st::QUANTITIES, format!("{e:#}"));
            PartQuantities::empty()
        }
    };

    progress.start(st::MASTERY);
    let mastery = match &config.account_id {
        Some(id) => {
            let (set, origin) = wf_relic::mastery::load_cached_with_origin(&client, id, MASTERY_TTL, &quantities).await;
            match origin {
                Ok(origin) => progress.origin(st::MASTERY, &origin, &format!("{} Primes", set.len())),
                Err(e) => progress.fail(st::MASTERY, format!("{e} — mastery unknown, nothing shown as mastered")),
            }
            set
        }
        None => {
            progress.skip(st::MASTERY, "no account id set (Home tab) — nothing shown as mastered");
            MasterySet::default()
        }
    };

    progress.start(st::OWNED);
    let inventory = OwnedInventory::open();
    let (owned, owned_parts, owned_rivens) = (inventory.relics(), inventory.parts(), inventory.rivens());
    progress.done(
        st::OWNED,
        format!(
            "{} relics, {} Prime Parts, {} rivens{}",
            owned.as_ref().map_or(0, |o| o.value.len()),
            owned_parts.iter().count(),
            owned_rivens.len(),
            match wf_mem::last_scan_age() {
                Some(age) => format!(" — last memory scan {}", wf_cache::format_age(age)),
                None => " — never memory-scanned".to_string(),
            }
        ),
    );

    progress.start(st::FISSURES);
    let active_tiers = match wf_data::worldstate::fetch(&client, &config.platform).await {
        Ok(ws) => {
            let tiers = ws.active_fissure_tiers();
            progress.done(st::FISSURES, format!("{} relic tiers active", tiers.len()));
            tiers
        }
        Err(e) => {
            progress.warn(st::FISSURES, format!("{e:#} — no fissures flagged as active"));
            HashSet::default()
        }
    };

    let market = wf_data::market::MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache();
    progress.start(st::ITEMS);
    let item_index =
        match ItemIndex::load_cached_with_origin(&client, CATALOGUE_TTL, &config.market_platform).await {
            Ok((items, origin)) => {
                progress.origin(st::ITEMS, &origin, &format!("{} items", items.len()));
                items
            }
            Err(e) => {
                tracing::warn!("item catalogue load failed: {e:#}");
                progress.fail(st::ITEMS, format!("{e:#} — prices unavailable"));
                ItemIndex::new(Vec::new())
            }
        };

    // Relic-level sell prices (Relics & Plan/Sell tabs) and Set prices
    // (Relics & Plan/Buy or Farm tabs) are no longer fetched here: both are
    // now fetched lazily, on first view of a tab that needs them, with
    // automatic per-item retry (see ADR-0012 and
    // `BrowseApp::ensure_lazy_prices`) rather than once, eagerly, with no
    // retry if a lookup times out.
    progress.start(st::FARM_PRICES);
    let mut farm_prices = HashMap::new();
    if let Some(owned) = &owned {
        // Prices are only needed for relics with a confirmed count (what the
        // Farm tab ranks); seen-only copies don't drive it.
        let counts = wf_relic::owned_counts(&owned.value);
        let reward_names = wf_relic::farm_reward_names(&counts, &index, &mastery);
        let resolved: Vec<(String, String)> = reward_names
            .into_iter()
            .filter_map(|name| item_index.best_match(&name).map(|m| (name, m.item.slug.clone())))
            .collect();
        let fresh = count_fresh_prices(&cache, resolved.iter().map(|(_, slug)| slug.as_str()));
        let total = resolved.len();
        let fetched = fetch_prices(resolved, &cache, &market, &|n, t| {
            progress.detail(st::FARM_PRICES, format!("{n} / {t}"))
        })
        .await;
        progress_prices(progress, st::FARM_PRICES, total, fresh, &fetched);
        farm_prices = fetched.into_iter().map(|(k, (plat, _))| (k, plat)).collect();
    } else {
        progress.skip(st::FARM_PRICES, "no owned relics yet");
    }

    // Ducats-tab pricing: every owned Prime Part's plat price, resolved once
    // at launch like sell/farm/set pricing above. A newly-scanned part shows
    // its ducat value immediately (`part_market_info` below is catalogue-wide,
    // not owned-driven) but waits for its plat price until the next launch,
    // same as every other owned-driven price in this app.
    progress.start(st::PART_PRICES);
    let owned_part_names: Vec<String> = owned_parts
        .iter()
        .map(|(part, _)| wf_relic::reward_label(&part))
        .collect();
    let resolved_owned_parts: Vec<(String, String)> = owned_part_names
        .into_iter()
        .filter_map(|name| item_index.best_match(&name).map(|m| (name, m.item.slug.clone())))
        .collect();
    let fresh = count_fresh_prices(&cache, resolved_owned_parts.iter().map(|(_, slug)| slug.as_str()));
    let total = resolved_owned_parts.len();
    let fetched =
        fetch_prices(resolved_owned_parts, &cache, &market, &|n, t| {
            progress.detail(st::PART_PRICES, format!("{n} / {t}"))
        })
        .await;
    progress_prices(progress, st::PART_PRICES, total, fresh, &fetched);
    let ducat_prices = fetched.into_iter().map(|(k, (plat, _))| (k, plat)).collect();

    cache.save();

    // The Rivens tab's weapon → market-slug map, for its lazy Verdict fetch
    // target set (see `riven_verdict_targets`/ADR-0020). The Verdict fetch
    // itself (`/v1/auctions/search`, one call per distinct owned weapon) is
    // lazy-on-view with its own rate limiter (ADR-0020), same as relic/Set
    // prices under ADR-0012, and so isn't triggered from here.
    //
    // Disk-cached (weekly TTL, stale-served on failure): this endpoint can
    // 429 on its own even though it sits outside ADR-0020's own rate
    // limiter, and with nothing to fall back on, one rate-limited launch
    // silently disabled every live Verdict for the whole session (see
    // `wf_relic::riven_weapon_slugs`'s doc).
    progress.start(st::RIVEN_SLUGS);
    let riven_slug_by_weapon = match wf_relic::riven_weapon_slugs::load_cached_with_origin(
        &client,
        &config.market_platform,
        CATALOGUE_TTL,
    )
    .await
    {
        Ok((map, origin)) => {
            progress.origin(st::RIVEN_SLUGS, &origin, &format!("{} weapons", map.len()));
            map
        }
        Err(e) => {
            tracing::warn!("riven weapon slug catalogue load failed: {e:#}");
            progress.fail(st::RIVEN_SLUGS, format!("{e:#} — riven verdicts unavailable"));
            HashMap::new()
        }
    };

    let part_market = wf_relic::part_market_info(&quantities, &item_index);
    progress.finish();

    LoadedData {
        index,
        mastery,
        quantities,
        owned,
        owned_parts,
        owned_rivens,
        active_tiers,
        prices: Prices { sell: HashMap::new(), farm: farm_prices, set: HashMap::new(), ducats: ducat_prices },
        part_market,
        item_index,
        riven_slug_by_weapon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_indices_match_the_step_table() {
        let load = startup_progress().snapshot();
        assert_eq!(load.steps.len(), startup_step::RIVEN_SLUGS + 1);
        assert_eq!(load.steps[startup_step::PART_PRICES].label, "Prices for your owned Prime Parts");
    }
}

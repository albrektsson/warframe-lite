//! Everything the tabs show, and the background task that loads and refreshes
//! it.

use crate::*;

/// How often to check for inventory files replaced by another process.
const INVENTORY_INTERVAL: Duration = Duration::from_secs(1);

/// Base interval for open Fissures and idle UI repaints.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Ceiling on the poll loop's failure backoff (see [`wf_data::poll::backoff_interval`]),
/// mirroring the overlay's `WORLDSTATE_RETRY_CAP`.
pub(crate) const POLL_RETRY_CAP: Duration = Duration::from_secs(600);

/// Jitter fraction applied to the poll interval (issue #100), so relaunch
/// clustering across independent installs doesn't line up into a
/// synchronized burst against DE's server.
pub(crate) const POLL_JITTER: f64 = 0.2;

/// Ceiling on the one-time random delay before `load_data`'s first network
/// call (issue #100) — see [`wf_data::poll::startup_delay`].
pub(crate) const STARTUP_JITTER_MAX: Duration = Duration::from_secs(3);

/// `(key, market slug)` pairs for a [`LazyMap`] to fetch.
pub(crate) type PriceTargets = Vec<(String, String)>;

/// The player's mastery, as far as it could be read.
#[derive(Clone)]
pub(crate) struct Mastery {
    pub(crate) set: Arc<MasterySet>,
    /// The account it was read for.
    pub(crate) account: Option<String>,
}

impl Mastery {
    /// Read `account`'s mastery: from the cache while that is fresh, so cheap
    /// enough for every poll tick, which is also how a failed read is retried.
    pub(crate) async fn load(
        client: &reqwest::Client,
        account: Option<String>,
        quantities: &PartQuantities,
    ) -> (Self, Option<wf_data::cache::Origin>) {
        let (set, origin) = wf_relic::mastery::load(client, account.as_deref(), quantities).await;
        (Self { set: Arc::new(set), account }, origin)
    }

    /// Why mastery is unknown, if it is, and what to do about it.
    pub(crate) fn unknown_because(&self) -> Option<String> {
        let why = self.set.unknown_because()?;
        let hint = if self.account.is_none() { " (add it in Settings)" } else { "" };
        Some(format!("{why}{hint}"))
    }
}

/// What [`load_and_poll`] keeps current while the window is open.
pub(crate) struct Live {
    /// What every unmastered Prime still needs.
    pub(crate) bom_plans: Vec<wf_relic::BomPlan>,
    /// Freshest and stalest Intact scan ages `(newest, oldest)`; `None` when
    /// nothing has been scanned.
    pub(crate) owned_age_range: Option<(Duration, Duration)>,
    pub(crate) fissures: Vec<Fissure>,
    /// What was scanned, per refinement; empty when nothing was.
    pub(crate) owned_relics: wf_relic::OwnedRelics,
    pub(crate) owned_parts: OwnedParts,
    /// The owned rivens by weapon. Their listing statistics are read from
    /// [`LazyVerdicts`] when drawn (ADR-0020).
    pub(crate) advisor: Arc<wf_relic::riven_advisor::Inventory>,
    pub(crate) riven_groups: Vec<RivenGroup>,
}

/// Launch-time [`load_data`] plus the first [`Live::compute`] derived from
/// it, gated behind `None` until the background load ([`load_and_poll`])
/// finishes — every tab that needs either renders a "Loading…" placeholder
/// until then instead of `main` blocking the window from opening on it.
pub(crate) struct Loaded {
    pub(crate) mastery: Mastery,
    pub(crate) mastery_rows: Vec<MasteryEntry>,
    pub(crate) live: Live,
    pub(crate) quantities: Arc<PartQuantities>,
    /// Vaulted status and ducat value per Prime Part.
    pub(crate) part_market: Arc<HashMap<PrimePart, PartMarketInfo>>,
    /// The whole relic catalogue.
    pub(crate) index: Arc<RelicIndex>,
    /// Market slugs of everything that is vaulted, relics included.
    pub(crate) vaulted_slugs: Arc<HashSet<String>>,
    /// Market slug of every item, by the part its name stands for; a Prime's
    /// Set is its part "Set".
    pub(crate) item_slugs: Arc<HashMap<PrimePart, String>>,
    /// What each market slug cost and fetched when it was last looked up,
    /// however long ago: good enough to rank by until fresh prices arrive.
    pub(crate) last_prices: Arc<HashMap<String, PriceSummary>>,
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

/// The catalogue-side inputs [`Live::compute`] needs.
#[derive(Clone, Copy)]
pub(crate) struct StaticData<'a> {
    pub(crate) index: &'a RelicIndex,
    pub(crate) mastery: &'a MasterySet,
    pub(crate) quantities: &'a PartQuantities,
}

impl Loaded {
    /// The `fetched` asking price of `slug`, or else the last one known. `None`
    /// if neither.
    pub(crate) fn known_ask(&self, fetched: Lazy<u32>, slug: &str) -> Option<Option<u32>> {
        match fetched {
            Lazy::Ready(price) => Some(price),
            Lazy::Loading => self.last_prices.get(slug).map(|last| last.lowest_sell),
        }
    }

    /// [`Self::known_ask`] for `part`, which nobody can sell if the market
    /// doesn't list it.
    pub(crate) fn known_price(&self, part: &PrimePart, fetched: Lazy<u32>) -> Lazy<u32> {
        match self.item_slugs.get(part) {
            Some(slug) => self.known_ask(fetched, slug).map_or(Lazy::Loading, Lazy::Ready),
            None => Lazy::Ready(None),
        }
    }

    /// `price`, with what `slug` last cost and fetched where that's still
    /// loading.
    pub(crate) fn or_last_known(&self, price: SellPrice, slug: &str) -> SellPrice {
        let Some(last) = self.last_prices.get(slug) else { return price };
        let or = |fetched, last| if fetched == Lazy::Loading { Lazy::Ready(last) } else { fetched };
        SellPrice { offer: or(price.offer, last.highest_buy), ask: or(price.ask, last.lowest_sell) }
    }

    /// The best known price of a relic's reward; `None` if it isn't known.
    pub(crate) fn reward_price(&self, fetched: &LazyPrices, name: &str) -> Option<Option<u32>> {
        match self.item_slugs.get(&wf_relic::prime_part(name)) {
            Some(slug) => self.known_ask(fetched.get(name), slug),
            // Nobody can sell what the market doesn't list, but without the
            // item catalogue that isn't known.
            None => (!self.item_slugs.is_empty()).then_some(None),
        }
    }

    /// What to fetch so that every reward of `relic` has a fresh price.
    pub(crate) fn reward_targets(&self, relic: &RelicInfo) -> PriceTargets {
        let target = |name: &String| Some((name.clone(), self.item_slugs.get(&wf_relic::prime_part(name))?.clone()));
        relic.rewards.iter().filter_map(|r| target(&r.item_name)).collect()
    }

    pub(crate) fn relic_ctx(&self) -> wf_relic::RelicContext<'_> {
        wf_relic::RelicContext {
            index: &self.index,
            mastery: &self.mastery.set,
            quantities: &self.quantities,
            owned_parts: &self.live.owned_parts,
        }
    }
}

impl Live {
    /// Copies of `relic` in any refinement: `None` if there are none, `Some(0)`
    /// if it has only been Seen.
    pub(crate) fn owned_copies(&self, relic: &str) -> Option<u32> {
        let entries = self.owned_relics.get(relic)?;
        let count: u32 = entries.values().filter_map(|e| e.count.as_ref().map(|c| c.value)).sum();
        let seen = entries.values().any(|e| e.seen && e.count.is_none());
        (count > 0 || seen).then_some(count)
    }

    /// Derive the live view from a fresh read of what the player owns and the
    /// open Fissures.
    pub(crate) fn compute(
        owned: Option<&wf_data::cache::Stamped<wf_relic::OwnedRelics>>,
        owned_parts: &OwnedParts,
        owned_rivens: &OwnedRivens,
        static_data: &StaticData,
        fissures: Vec<Fissure>,
    ) -> Self {
        let StaticData { index, mastery, quantities } = *static_data;
        let mut live = Self {
            bom_plans: wf_relic::bom_plans(index, mastery, quantities, owned_parts),
            owned_age_range: None,
            fissures,
            owned_relics: wf_relic::OwnedRelics::new(),
            owned_parts: owned_parts.clone(),
            advisor: Arc::new(wf_relic::riven_advisor::Inventory::local()),
            riven_groups: group_owned_rivens(owned_rivens),
        };
        live.set_owned_relics(owned);
        live
    }

    pub(crate) fn set_owned_relics(&mut self, owned: Option<&wf_data::cache::Stamped<wf_relic::OwnedRelics>>) {
        self.owned_age_range = owned.and_then(|o| wf_relic::intact_age_range(&o.value));
        self.owned_relics = owned.map(|o| o.value.clone()).unwrap_or_default();
    }
}

/// See [`Loaded::item_slugs`].
pub(crate) fn item_slugs(items: &ItemIndex) -> HashMap<PrimePart, String> {
    items.all().iter().map(|item| (wf_relic::prime_part(&item.name), item.slug.clone())).collect()
}

/// See [`Loaded::vaulted_slugs`].
fn vaulted_slugs(items: &ItemIndex) -> HashSet<String> {
    items.all().iter().filter(|item| item.vaulted).map(|item| item.slug.clone()).collect()
}

/// See [`Loaded::last_prices`].
fn last_prices(items: &ItemIndex, platform: &str) -> HashMap<String, PriceSummary> {
    let cache = wf_relic::price_cache(platform);
    let price = |slug: &String| Some((slug.clone(), cache.get(slug)?.value));
    items.all().iter().filter_map(|item| price(&item.slug)).collect()
}

/// Publish the initial data, then refresh each source independently.
pub(crate) async fn load_and_poll(
    loaded: Arc<Mutex<Option<Loaded>>>,
    config: Config,
    mut account: tokio::sync::watch::Receiver<Option<String>>,
    scan_notify: Arc<tokio::sync::Notify>,
    load_progress: Progress,
    scan_progress: SharedScanProgress,
    ctx: egui::Context,
) {
    let inventory = OwnedInventory::open();
    let revision = inventory.revision();
    let LoadedData {
        index,
        mastery,
        quantities,
        owned,
        owned_parts,
        owned_rivens,
        fissures,
        part_market,
        item_index,
        riven_slug_by_weapon,
    } = load_data(&config, &mut account, &load_progress).await;
    let quantities = Arc::new(quantities);
    let index = Arc::new(index);
    let live = Live::compute(
        owned.as_ref(),
        &owned_parts,
        &owned_rivens,
        &StaticData { index: &index, mastery: &mastery.set, quantities: &quantities },
        fissures,
    );
    *lock_loaded(&loaded) = Some(Loaded {
        mastery_rows: wf_relic::mastery_browser(&index, &mastery.set),
        mastery,
        live,
        quantities: quantities.clone(),
        part_market: Arc::new(part_market),
        index: index.clone(),
        item_slugs: Arc::new(item_slugs(&item_index)),
        last_prices: Arc::new(last_prices(&item_index, &config.market_platform)),
        vaulted_slugs: Arc::new(vaulted_slugs(&item_index)),
        riven_slug_by_weapon: Arc::new(riven_slug_by_weapon),
    });

    ctx.request_repaint();

    let client = wf_data::http_client();
    let profiles = wf_relic::mastery::follow(&client, &quantities, account, |account, set| {
        let parts = {
            let guard = lock_loaded(&loaded);
            let Some(l) = guard.as_ref() else { return };
            if l.mastery.account == account && *l.mastery.set == set {
                return;
            }
            l.live.owned_parts.clone()
        };
        let plans = wf_relic::bom_plans(&index, &set, &quantities, &parts);
        let rows = wf_relic::mastery_browser(&index, &set);
        if let Some(l) = lock_loaded(&loaded).as_mut() {
            l.live.bom_plans = plans;
            l.mastery_rows = rows;
            l.mastery = Mastery { account, set: Arc::new(set) };
        }
        ctx.request_repaint();
    });
    let local = poll_inventory(&inventory, revision, &scan_notify, |change| {
        if change == InventoryRefresh::Relics {
            let owned = inventory.relics();
            if let Some(l) = lock_loaded(&loaded).as_mut() {
                l.live.set_owned_relics(owned.as_ref());
            }
            ctx.request_repaint();
            return;
        }
        let progress = if change == InventoryRefresh::Scan {
            scan_progress.lock().unwrap_or_else(|p| p.into_inner()).clone()
        } else {
            None
        };
        if let Some(p) = &progress {
            p.start(scan_step::REFRESH);
        }
        let Some((mastery, fissures)) = lock_loaded(&loaded)
            .as_ref()
            .map(|l| (l.mastery.set.clone(), l.live.fissures.clone()))
        else { return };
        let live = Live::compute(
            inventory.relics().as_ref(),
            &inventory.parts(),
            &inventory.rivens(),
            &StaticData { index: &index, mastery: &mastery, quantities: &quantities },
            fissures,
        );
        if let Some(l) = lock_loaded(&loaded).as_mut() {
            l.live = live;
        }
        if let Some(p) = progress {
            p.done(scan_step::REFRESH, "tabs now show the new scan");
            p.finish();
        }
        ctx.request_repaint();
    });
    tokio::select! {
        _ = profiles => {}
        _ = local => {}
        _ = poll_fissures(&client, &loaded, &ctx) => {}
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InventoryRefresh {
    Relics,
    All,
    Scan,
}

async fn poll_inventory(
    inventory: &OwnedInventory,
    mut previous: wf_relic::inventory::InventoryRevision,
    notify: &tokio::sync::Notify,
    mut refresh: impl FnMut(InventoryRefresh),
) {
    let mut tick = tokio::time::interval(INVENTORY_INTERVAL);
    let mut last_read = tokio::time::Instant::now();
    loop {
        let scan = tokio::select! {
            _ = tick.tick() => false,
            () = notify.notified() => true,
        };
        let revision = inventory.revision();
        let change = if scan {
            InventoryRefresh::Scan
        } else if !previous.same_parts_and_rivens(&revision) {
            InventoryRefresh::All
        } else if revision != previous || last_read.elapsed() >= POLL_INTERVAL {
            InventoryRefresh::Relics
        } else {
            continue;
        };
        previous = revision;
        refresh(change);
        last_read = tokio::time::Instant::now();
    }
}

async fn poll_fissures(client: &reqwest::Client, loaded: &Mutex<Option<Loaded>>, ctx: &egui::Context) {
    let mut failures = 0;
    loop {
        let interval = wf_data::poll::backoff_interval(POLL_INTERVAL, failures, POLL_RETRY_CAP);
        tokio::time::sleep(wf_data::poll::jitter(interval, POLL_JITTER)).await;
        match wf_data::worldstate::fetch(client).await {
            Ok(ws) => {
                failures = 0;
                if let Some(l) = lock_loaded(loaded).as_mut() {
                    l.live.fissures = ws.fissures;
                }
                ctx.request_repaint();
            }
            Err(e) => {
                failures += 1;
                tracing::warn!("worldstate refresh failed: {e:#}");
            }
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
    pub const RIVEN_SLUGS: usize = 7;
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
            ("Active fissures", "DE's world state (api.warframe.com)"),
            ("Item catalogue", "local cache (weekly), else api.warframe.market"),
            ("Riven weapon list", "local cache (weekly), else api.warframe.market"),
        ],
    )
}

/// What the window opens with: the catalogues, plus a first read of mastery, the
/// owned inventory and active Fissures, which [`load_and_poll`] keeps current. Prices
/// aren't included; each tab fetches its own (see [`LazyPrices`]).
pub(crate) struct LoadedData {
    pub(crate) index: RelicIndex,
    pub(crate) mastery: Mastery,
    pub(crate) quantities: PartQuantities,
    pub(crate) owned: Option<wf_data::cache::Stamped<wf_relic::OwnedRelics>>,
    pub(crate) owned_parts: OwnedParts,
    /// Every decoded Unveiled riven from the last mem-scan (`rivens.json`),
    /// if any — see [`wf_relic::owned_rivens`].
    pub(crate) owned_rivens: OwnedRivens,
    pub(crate) fissures: Vec<Fissure>,
    /// Vaulted status + ducat value per Prime Part, resolved once against the
    /// item catalogue — see
    /// [`wf_relic::part_market_info`].
    pub(crate) part_market: HashMap<PrimePart, PartMarketInfo>,
    pub(crate) item_index: ItemIndex,
    /// warframe.market's riven-eligible weapon catalogue slug map — see
    /// [`Loaded::riven_slug_by_weapon`]'s doc for why this stays eager while
    /// the Verdict fetch itself (ADR-0020) doesn't.
    pub(crate) riven_slug_by_weapon: HashMap<String, String>,
}

/// A [`lazy::fetch_batch`] lookup for the platinum price of a market slug.
pub(crate) fn price_lookup<'a>(
    cache: &'a wf_relic::PriceCache,
    market: &'a wf_data::market::MarketClient,
    ttl: Duration,
) -> impl Fn(String) -> futures::future::BoxFuture<'a, (Option<u32>, wf_relic::FetchStatus)> {
    move |slug| {
        Box::pin(async move {
            let opts = wf_relic::PriceOpts {
                fetch_timeout: Duration::from_secs(30),
                fresh_ttl: ttl,
            };
            wf_relic::cached_plat_status(cache, market, &slug, opts).await
        })
    }
}

/// Load everything in [`LoadedData`], falling back to empty (or, for mastery,
/// unknown) values on failure rather than blocking the GUI from opening at all.
pub(crate) async fn load_data(
    config: &Config,
    account: &mut tokio::sync::watch::Receiver<Option<String>>,
    progress: &Progress,
) -> LoadedData {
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

    let relics = async {
        progress.start(st::RELICS);
        match RelicIndex::load_cached_with_origin(&client).await {
            Ok((index, origin)) => {
                progress.origin(st::RELICS, &origin, &format!("{} relics", index.all().len()));
                index
            }
            Err(e) => {
                tracing::warn!("relic catalogue load failed: {e:#}");
                progress.fail(st::RELICS, format!("{e:#}"));
                RelicIndex::new(Vec::new())
            }
        }
    };
    let parts = async {
        progress.start(st::QUANTITIES);
        let quantities = match PartQuantities::load_cached_with_origin(&client).await {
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
        let current_account = account.borrow_and_update().clone();
        let (mastery, origin) = Mastery::load(&client, current_account, &quantities).await;
        match (&origin, mastery.unknown_because()) {
            (Some(origin), _) => progress.origin(st::MASTERY, origin, &format!("{} Primes", mastery.set.len())),
            (None, why) => {
                let detail = format!("unknown — {}", why.unwrap_or_default());
                if mastery.account.is_some() {
                    progress.fail(st::MASTERY, detail);
                } else {
                    progress.skip(st::MASTERY, detail);
                }
            }
        }
        (quantities, mastery)
    };
    let world = async {
        progress.start(st::FISSURES);
        match wf_data::worldstate::fetch(&client).await {
            Ok(ws) => {
                progress.done(st::FISSURES, format!("{} relic tiers active", ws.active_fissure_tiers().len()));
                ws.fissures
            }
            Err(e) => {
                progress.warn(st::FISSURES, format!("{e:#} — no fissures flagged as active"));
                Vec::new()
            }
        }
    };
    let items = async {
        progress.start(st::ITEMS);
        match ItemIndex::load_cached_with_origin(&client, &config.market_platform).await {
            Ok((items, origin)) => {
                progress.origin(st::ITEMS, &origin, &format!("{} items", items.len()));
                items
            }
            Err(e) => {
                tracing::warn!("item catalogue load failed: {e:#}");
                progress.fail(st::ITEMS, format!("{e:#} — prices unavailable"));
                ItemIndex::new(Vec::new())
            }
        }
    };
    let slugs = async {
        progress.start(st::RIVEN_SLUGS);
        match wf_relic::riven_weapon_slugs::load_cached_with_origin(&client, &config.market_platform).await {
            Ok((map, origin)) => {
                progress.origin(st::RIVEN_SLUGS, &origin, &format!("{} weapons", map.len()));
                map
            }
            Err(e) => {
                tracing::warn!("riven weapon slug catalogue load failed: {e:#}");
                progress.fail(st::RIVEN_SLUGS, format!("{e:#} — riven verdicts unavailable"));
                HashMap::new()
            }
        }
    };
    let (index, (quantities, mastery), fissures, item_index, riven_slug_by_weapon) =
        tokio::join!(relics, parts, world, items, slugs);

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
                Some(age) => format!(" — last memory scan {}", wf_data::cache::format_age(age)),
                None => " — never memory-scanned".to_string(),
            }
        ),
    );

    let part_market = wf_relic::part_market_info(&quantities, &item_index);
    progress.finish();

    LoadedData {
        index,
        mastery,
        quantities,
        owned,
        owned_parts,
        owned_rivens,
        fissures,
        part_market,
        item_index,
        riven_slug_by_weapon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn inventory_tracks_local_changes_and_scan_notifications_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let inventory = OwnedInventory::at(wf_data::cache::Store::at(dir.path()));
        let notify = tokio::sync::Notify::new();
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        let poll = poll_inventory(&inventory, inventory.revision(), &notify, |change| {
            tx.send(change).unwrap();
        });
        let check = async {
            tokio::time::sleep(INVENTORY_INTERVAL * 3).await;
            assert!(events.try_recv().is_err());
            inventory.update_relics(|owned| {
                wf_relic::mark_seen(owned, "Neo T2", wf_relic::Refinement::Intact)
            }).unwrap();
            let deadline = INVENTORY_INTERVAL * 2;
            let mut next = async |timeout| tokio::time::timeout(timeout, events.recv()).await.unwrap().unwrap();
            assert_eq!(next(deadline).await, InventoryRefresh::Relics);
            inventory.reset_relics().unwrap();
            assert_eq!(next(deadline).await, InventoryRefresh::Relics);
            inventory.update_parts(|_| true).unwrap();
            assert_eq!(next(deadline).await, InventoryRefresh::All);
            notify.notify_one();
            assert_eq!(next(Duration::from_millis(50)).await, InventoryRefresh::Scan);
        };
        tokio::select! {
            _ = poll => panic!("inventory polling stopped"),
            _ = check => {}
        }
    }

    #[test]
    fn step_indices_match_the_step_table() {
        let load = startup_progress().snapshot();
        assert_eq!(load.steps.len(), startup_step::RIVEN_SLUGS + 1);
        assert_eq!(load.steps[startup_step::RIVEN_SLUGS].label, "Riven weapon list");
    }
}

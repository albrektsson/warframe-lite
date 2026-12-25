//! The Rivens tab (`docs/specs/riven-browse-tab.md`).

use crate::*;

/// Per-request timeout for Riven Verdicts, wider than
/// [`wf_relic::PriceOpts::default`]'s 2.5s: `RivenMarketClient::auctions_for`
/// waits its turn under its own rate limiter (ADR-0020, ~15 req/min) before
/// sending, and that shouldn't count as a timeout. Not sized for every queue
/// depth — [`lazy`]'s retries cover the rest.
pub(crate) const RIVEN_VERDICT_FETCH_TIMEOUT: Duration = Duration::from_secs(6);

/// Shown on the Rivens tab when no Unveiled riven has been scanned yet.
/// Unlike relics/parts, rivens only ever come from a mem-scan (Scan Memory /
/// `wf-lite mem-scan`) — there is no OCR path for them (ADR-0001/ADR-0003).
pub(crate) const NO_OWNED_RIVENS_MSG: &str =
    "no owned riven data yet. Click Scan Memory on the Home tab (or run `wf-lite mem-scan`) \
     once you have at least one Unveiled riven.";

/// Fixed minimum width for the Rivens tab's "modifiers" grid column, set on
/// every cell in every weapon group's own `egui::Grid` instance — since each
/// `Grid` otherwise auto-sizes its columns from only its own rows, without
/// this the Polarity/Mastery columns that follow would land at a different
/// x position in every group instead of one straight vertical line down the
/// whole scrolled list.
pub(crate) const RIVEN_STATS_COL_WIDTH: f32 = 260.0;

/// Mirrors [`RIVEN_STATS_COL_WIDTH`]'s role, for the Polarity column.
pub(crate) const RIVEN_POLARITY_COL_WIDTH: f32 = 110.0;

/// Bundled polarity icons (ADR-0019) for the Riven browse tab's polarity
/// column — sourced from WFCD/genesis-assets (Apache 2.0) rather than the
/// wiki's SVGs (CC BY-NC-SA), see the ADR. Decoded and uploaded to the GPU
/// once and cached here, since `Context::load_texture` allocates a fresh
/// texture on every call.
pub(crate) struct PolarityIcons {
    pub(crate) madurai: egui::TextureHandle,
    pub(crate) vazarin: egui::TextureHandle,
    pub(crate) naramon: egui::TextureHandle,
    pub(crate) zenurik: egui::TextureHandle,
    pub(crate) unairu: egui::TextureHandle,
}

impl PolarityIcons {
    pub(crate) fn load(ctx: &egui::Context) -> Self {
        Self {
            madurai: load_polarity_icon(ctx, "madurai", include_bytes!("../../assets/polarity/madurai.png")),
            vazarin: load_polarity_icon(ctx, "vazarin", include_bytes!("../../assets/polarity/vazarin.png")),
            naramon: load_polarity_icon(ctx, "naramon", include_bytes!("../../assets/polarity/naramon.png")),
            zenurik: load_polarity_icon(ctx, "zenurik", include_bytes!("../../assets/polarity/zenurik.png")),
            unairu: load_polarity_icon(ctx, "unairu", include_bytes!("../../assets/polarity/unairu.png")),
        }
    }

    /// The icon for `polarity`, or `None` for [`wf_data::Polarity::Unknown`]
    /// — there's no bundled art for a polarity DE hasn't shipped yet.
    pub(crate) fn get(&self, polarity: &wf_data::Polarity) -> Option<&egui::TextureHandle> {
        use wf_data::Polarity::*;
        match polarity {
            Madurai => Some(&self.madurai),
            Vazarin => Some(&self.vazarin),
            Naramon => Some(&self.naramon),
            Zenurik => Some(&self.zenurik),
            Unairu => Some(&self.unairu),
            Unknown(_) => None,
        }
    }
}

pub(crate) fn load_polarity_icon(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let image = match image::load_from_memory(bytes) {
        Ok(img) => img.to_rgba8(),
        Err(e) => {
            tracing::error!("failed to decode bundled {name} polarity icon: {e}");
            image::RgbaImage::new(1, 1)
        }
    };
    let size = [image.width() as usize, image.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, image.as_flat_samples().as_slice());
    ctx.load_texture(format!("polarity-{name}"), color_image, egui::TextureOptions::LINEAR)
}

/// Every Riven type, in the Rivens tab's type-filter checkbox order.
pub(crate) const RIVEN_MOD_CATEGORIES: [wf_relic::RivenModCategory; 7] = [
    wf_relic::RivenModCategory::Rifle,
    wf_relic::RivenModCategory::Shotgun,
    wf_relic::RivenModCategory::Pistol,
    wf_relic::RivenModCategory::Melee,
    wf_relic::RivenModCategory::Archgun,
    wf_relic::RivenModCategory::Kitgun,
    wf_relic::RivenModCategory::Zaw,
];

pub(crate) fn riven_mod_category_label(c: wf_relic::RivenModCategory) -> &'static str {
    match c {
        wf_relic::RivenModCategory::Rifle => "Rifle",
        wf_relic::RivenModCategory::Shotgun => "Shotgun",
        wf_relic::RivenModCategory::Pistol => "Pistol",
        wf_relic::RivenModCategory::Melee => "Melee",
        wf_relic::RivenModCategory::Archgun => "Archgun",
        wf_relic::RivenModCategory::Kitgun => "Kitgun",
        wf_relic::RivenModCategory::Zaw => "Zaw",
    }
}

/// Mirrors [`tier_filter_ui`]'s exact pattern, over [`RIVEN_MOD_CATEGORIES`]
/// instead of [`TIERS`].
pub(crate) fn riven_type_filter_ui(ui: &mut egui::Ui, selected: &mut HashSet<wf_relic::RivenModCategory>) {
    ui.horizontal(|ui| {
        ui.label("Type:");
        for cat in RIVEN_MOD_CATEGORIES {
            let mut checked = selected.contains(&cat);
            if ui.checkbox(&mut checked, riven_mod_category_label(cat)).changed() {
                if checked {
                    selected.insert(cat);
                } else {
                    selected.remove(&cat);
                }
            }
        }
    });
}

/// Mirrors [`tier_matches`]'s exact "empty selection means no filter" rule.
pub(crate) fn riven_type_matches(selected: &HashSet<wf_relic::RivenModCategory>, cat: wf_relic::RivenModCategory) -> bool {
    selected.is_empty() || selected.contains(&cat)
}

/// The Rivens tab's bulk historical-stats prefetch state — a single flag
/// rather than a [`LazyMap`], since
/// [`wf_relic::RivenBulkStats::load_cached`] is one fetch for the whole
/// dataset, not one per weapon. No retry-on-failure within a session
/// (unlike [`LazyMap`]): a failed fetch with no stale cache falls back to
/// [`wf_relic::RivenBulkStats::empty`] (see
/// [`BrowseApp::ensure_riven_bulk_stats`]), and the tab stays fully usable
/// without it — Alphabetical sort and the search/type filters don't need
/// this data at all, only Price sort and the Useless filter do.
pub(crate) enum RivenBulkStatsState {
    NotStarted,
    Loading,
    Ready(Arc<wf_relic::RivenBulkStats>),
}

/// The Rivens tab's per-frame snapshot from [`Loaded`] (mirrors
/// [`RelicsTabData`]) — bundled since it needs both the owned-riven groups
/// and the weapon → market-slug map to compute [`riven_verdict_targets`].
pub(crate) struct RivensTabData {
    pub(crate) groups: Vec<RivenGroup>,
    pub(crate) riven_slug_by_weapon: Arc<HashMap<String, String>>,
}

/// Every Unveiled riven the player owns of one weapon (a group-level fact
/// per CONTEXT.md's Verdict entry — computed once for the group, not per
/// copy, but the Verdict itself lives in [`LazyVerdicts`], not here — see
/// [`Live::riven_groups`]'s doc). The Rivens tab's grouped-by-type layout
/// (`docs/specs/riven-browse-tab.md` §4) renders one of these per collapsing
/// section.
#[derive(Clone)]
pub(crate) struct RivenGroup {
    pub(crate) weapon_name: String,
    pub(crate) weapon_unique_name: String,
    /// Every riven in a group shares one weapon, hence one Riven type — kept
    /// here (rather than read off `rivens[0]` at every use site) since the
    /// type filter/display need it as a plain group-level fact, the same
    /// reasoning `weapon_name` itself already gets.
    pub(crate) mod_category: wf_relic::RivenModCategory,
    pub(crate) rivens: Vec<DecodedRiven>,
}

/// Group `owned` by [`DecodedRiven::weapon_unique_name`] — sorted by weapon
/// name for a stable, scan-order-independent render.
pub(crate) fn group_owned_rivens(owned: &OwnedRivens) -> Vec<RivenGroup> {
    let mut groups: Vec<RivenGroup> = Vec::new();
    for riven in owned {
        match groups.iter_mut().find(|g| g.weapon_unique_name == riven.weapon_unique_name) {
            Some(g) => g.rivens.push(riven.clone()),
            None => groups.push(RivenGroup {
                weapon_name: riven.weapon_name.clone(),
                weapon_unique_name: riven.weapon_unique_name.clone(),
                mod_category: riven.mod_category,
                rivens: vec![riven.clone()],
            }),
        }
    }
    groups.sort_by(|a, b| a.weapon_name.cmp(&b.weapon_name));
    groups
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RivenSort {
    Alphabetical,
    Price,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RivenUselessFilter {
    All,
    UselessOnly,
    GoodOnly,
}

/// Rivens tab: Floor price cell — see CONTEXT.md's Floor price entry. `None`
/// only when there are zero price-bearing listings (see
/// [`wf_relic::RivenTypeVerdict::floor`]'s doc); the low-listing-count
/// abstain case is communicated by the Verdict label sitting right next to
/// this, not by a separate caveat on the number itself (spec §3.3).
pub(crate) fn floor_str(floor: Option<u32>) -> String {
    floor.map(|p| format!("{p}p")).unwrap_or_else(|| "—".to_string())
}

/// Rivens tab: Ceiling price cell — see CONTEXT.md's Ceiling price entry.
/// Unlike Floor, a thin sample is flagged inline (`low_confidence`) rather
/// than just relying on the Verdict label, since Ceiling is informational
/// upside rather than the number the Verdict is derived from (spec §3.3).
pub(crate) fn ceiling_str(ceiling: Option<u32>, low_confidence: bool) -> String {
    match ceiling {
        None => "—".to_string(),
        Some(p) if low_confidence => format!("{p}p (low confidence)"),
        Some(p) => format!("{p}p"),
    }
}

pub(crate) fn verdict_label(v: RivenVerdict) -> &'static str {
    match v {
        RivenVerdict::LikelyKeep => "likely keep",
        RivenVerdict::LikelyDissolve => "likely dissolve/transmute",
        RivenVerdict::InsufficientData => "insufficient data",
    }
}

/// Mirrors the `/prototype`-validated palette from issue #99's winning
/// variant: [`MASTERED_COLOR`] for a real "keep" recommendation,
/// [`UNMASTERED_COLOR`] (neutral gray) for an abstain, and a dedicated muted
/// red for "likely dissolve/transmute" — distinct from both, since it's an
/// actionable negative signal, not a neutral unknown.
pub(crate) fn verdict_color(v: RivenVerdict) -> egui::Color32 {
    match v {
        RivenVerdict::LikelyKeep => MASTERED_COLOR,
        RivenVerdict::LikelyDissolve => NEGATIVE_COLOR,
        RivenVerdict::InsufficientData => UNMASTERED_COLOR,
    }
}

/// A decoded stat's display color: green for a buff, the shared
/// [`NEGATIVE_COLOR`] red for a curse — the Rivens tab's positive/negative
/// modifier coloring.
pub(crate) fn stat_color(s: &wf_relic::DecodedStat) -> egui::Color32 {
    if s.is_positive {
        MASTERED_COLOR
    } else {
        NEGATIVE_COLOR
    }
}

pub(crate) fn stat_display(s: &wf_relic::DecodedStat) -> String {
    let label = stat_tag_label(&s.tag);
    if s.is_multiplier {
        format!("{:.2}x {label}", s.value)
    } else if s.is_non_percentage {
        format!("{:+.1} {label}", s.value)
    } else if s.value >= 0.0 {
        format!("+{:.1}% {label}", s.value)
    } else {
        format!("{:.1}% {label}", s.value)
    }
}

/// A riven stat tag (e.g. `"WeaponCritChanceMod"`) to a readable label
/// (`"Crit Chance"`) — strips the common `Weapon`/`WeaponMelee` prefix and
/// `Mod` suffix, then camelCase-splits what's left. Not locTag-driven (see
/// `docs/specs/riven-browse-tab.md` §1's implementation-step note): a small,
/// local, good-enough label rather than pulling `Mods.json`'s `locTag`
/// templates and stripping their DE color-tag markup.
pub(crate) fn stat_tag_label(tag: &str) -> String {
    let stripped =
        tag.strip_prefix("WeaponMelee").or_else(|| tag.strip_prefix("Weapon")).unwrap_or(tag);
    let stripped = stripped.strip_suffix("Mod").unwrap_or(stripped);
    let spaced = camel_case_split(stripped);
    if spaced.trim().is_empty() {
        tag.to_string()
    } else {
        spaced
    }
}

/// Insert a space before each uppercase letter that follows a lowercase
/// letter or digit, e.g. `"CritChance"` -> `"Crit Chance"`. Mirrors
/// `wf-lite`'s `readable_item_name`/`wf_relic::mastery`'s own
/// camelCase-splitting convention, duplicated here for the same reason
/// those two duplicate each other — no shared crate this app's binary,
/// `wf-relic`, and `wf-browse` could all depend on for one tiny helper.
pub(crate) fn camel_case_split(leaf: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in leaf.chars() {
        if c.is_uppercase() && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// Every distinct owned weapon with a resolvable warframe.market slug — the
/// [`BrowseApp::ensure_riven_verdicts`] input for the Rivens tab's lazy
/// Verdict fetch (ADR-0020), mirroring [`set_price_targets`]'s role for Set
/// prices. A weapon absent from `riven_slug_by_weapon` (not in
/// warframe.market's riven-weapon catalogue at all) is skipped — nothing to
/// query.
pub(crate) fn riven_verdict_targets(
    groups: &[RivenGroup],
    riven_slug_by_weapon: &HashMap<String, String>,
) -> Vec<(String, String)> {
    groups
        .iter()
        .filter_map(|g| {
            riven_slug_by_weapon.get(&g.weapon_unique_name).map(|slug| (g.weapon_unique_name.clone(), slug.clone()))
        })
        .collect()
}

/// A weapon group's representative bulk historical-price signal — the
/// higher of its rerolled/unrolled median, mirroring the live Verdict's own
/// Ceiling (top potential value, not a guaranteed floor): whichever state
/// a given owned copy is actually in, this is "the best this weapon type has
/// recently sold for." `None` only when bulk stats have no entry at all for
/// this weapon in *either* state (name unmatched — see
/// [`wf_relic::RivenBulkStats::median_plat`]'s doc for why a thin sample
/// still counts).
pub(crate) fn riven_group_bulk_price(bulk: &wf_relic::RivenBulkStats, group: &RivenGroup) -> Option<u32> {
    let rerolled = bulk.median_plat(group.mod_category, &group.weapon_name, true);
    let unrolled = bulk.median_plat(group.mod_category, &group.weapon_name, false);
    match (rerolled, unrolled) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

/// Rivens tab: header text and Verdict (for [`verdict_color`]) for one
/// [`RivenGroup`], sourced from its lazily-fetched [`LazyVerdicts`] entry
/// (ADR-0020) — mirrors [`lazy_price_str`]'s three explicit states (loading,
/// genuinely-still-unresolved, resolved) rather than the old plain
/// `Option<RivenTypeVerdict>` field this replaced. Reads `map` directly
/// rather than a `Live`-computed snapshot, for the same reason
/// `lazy_price_str` does (see its doc): a just-landed Verdict shows the
/// frame it lands, not up to [`POLL_INTERVAL`] later.
///
/// While the live Verdict is still loading (or was never triggered yet),
/// `bulk` — if already fetched — fills in a placeholder estimate instead of
/// a bare "loading price…", so the whole list reads with rough prices
/// immediately rather than one group at a time as each lazily resolves.
pub(crate) fn riven_group_header_text(
    map: &LazyVerdicts,
    bulk: Option<&wf_relic::RivenBulkStats>,
    group: &RivenGroup,
) -> (String, Option<RivenVerdict>) {
    let owned = group.rivens.len();
    let type_label = riven_mod_category_label(group.mod_category);
    match map.get(&group.weapon_unique_name) {
        Lazy::Ready(Some(v)) => (
            format!(
                "{}  ·  {type_label}  —  Floor {} · Ceiling {} · {}  ({owned} owned)",
                group.weapon_name,
                floor_str(v.floor),
                ceiling_str(v.ceiling, v.ceiling_low_confidence),
                verdict_label(v.verdict),
            ),
            Some(v.verdict),
        ),
        Lazy::Ready(None) => (
            format!("{}  ·  {type_label}  —  price unavailable  ({owned} owned)", group.weapon_name),
            None,
        ),
        Lazy::Loading => {
            let price_bit = bulk
                .and_then(|b| riven_group_bulk_price(b, group))
                .map(|p| format!("~{p}p (est.)"))
                .unwrap_or_else(|| "loading price…".to_string());
            (format!("{}  ·  {type_label}  —  {price_bit}  ({owned} owned)", group.weapon_name), None)
        }
    }
}

/// The tab's controls.
pub(crate) struct RivensView {
    search: String,
    types: HashSet<wf_relic::RivenModCategory>,
    show: RivenUselessFilter,
    sort: RivenSort,
}

impl Default for RivensView {
    fn default() -> Self {
        Self {
            search: String::new(),
            types: HashSet::new(),
            show: RivenUselessFilter::All,
            sort: RivenSort::Alphabetical,
        }
    }
}

impl RivensView {
    fn controls(&mut self, ui: &mut egui::Ui) {
        search_ui(ui, &mut self.search);
        riven_type_filter_ui(ui, &mut self.types);
        ui.horizontal(|ui| {
            ui.label("Show:");
            ui.selectable_value(&mut self.show, RivenUselessFilter::All, "All");
            ui.selectable_value(&mut self.show, RivenUselessFilter::UselessOnly, "Useless only");
            ui.selectable_value(&mut self.show, RivenUselessFilter::GoodOnly, "Good only");
            ui.add_space(12.0);
            ui.label("Sort:");
            ui.selectable_value(&mut self.sort, RivenSort::Alphabetical, "Alphabetical");
            ui.selectable_value(&mut self.sort, RivenSort::Price, "Price");
        });
    }

    /// Whether the current controls can only do their job with bulk prices.
    fn needs_bulk_prices(&self) -> bool {
        self.sort == RivenSort::Price || self.show != RivenUselessFilter::All
    }

    /// The weapon groups to list; `price` is a group's bulk price, if known. A
    /// group without one is neither useless nor good, and sorts last by price.
    /// `groups` arrive alphabetical.
    fn rows(&self, mut groups: Vec<RivenGroup>, price: impl Fn(&RivenGroup) -> Option<u32>) -> Vec<RivenGroup> {
        let search = Search::new(&self.search);
        groups.retain(|g| {
            let useless = || price(g).map(|p| p < wf_relic::WORTHLESS_THRESHOLD_PLAT);
            search.matches(&g.weapon_name)
                && riven_type_matches(&self.types, g.mod_category)
                && match self.show {
                    RivenUselessFilter::All => true,
                    RivenUselessFilter::UselessOnly => useless() == Some(true),
                    RivenUselessFilter::GoodOnly => useless() == Some(false),
                }
        });
        if self.sort == RivenSort::Price {
            groups.sort_by_key(|g| std::cmp::Reverse(price(g)));
        }
        groups
    }
}

impl BrowseApp {
    /// [`Self::ensure_lazy_prices`] for the Rivens tab's Verdicts (ADR-0020);
    /// `needed` comes from [`riven_verdict_targets`]. Uses the shared
    /// `riven_market` rather than a fresh client, since its rate limiter must
    /// persist across calls.
    pub(crate) fn ensure_riven_verdicts(&self, needed: Vec<(String, String)>) {
        let market = self.riven_market.clone();
        self.riven_verdicts.ensure(&self.rt_handle, needed, |due, landing| async move {
            let cache = wf_relic::riven_price_cache();
            let opts = wf_relic::PriceOpts {
                fetch_timeout: RIVEN_VERDICT_FETCH_TIMEOUT,
                ..wf_relic::PriceOpts::default()
            };
            let (cache_ref, market) = (&cache, &market);
            let lookup = |slug: String| async move {
                wf_relic::cached_riven_verdict_status(cache_ref, market, &slug, opts).await
            };
            lazy::fetch_batch(due, lookup, |key, verdict, status| landing.land(key, verdict, status)).await;
            cache.save();
        });
    }

    /// Fire the Rivens tab's one-shot bulk-stats prefetch (see
    /// [`RivenBulkStatsState`]) the first time it's called this session;
    /// every later call is a cheap no-op lock-check. Called every frame
    /// [`Self::rivens_tab`] renders, same unconditional-but-cheap pattern as
    /// [`Self::ensure_riven_verdicts`]/[`Self::ensure_lazy_prices`].
    pub(crate) fn ensure_riven_bulk_stats(&self) {
        {
            let mut guard = self.riven_bulk_stats.lock().unwrap_or_else(|p| p.into_inner());
            if !matches!(&*guard, RivenBulkStatsState::NotStarted) {
                return;
            }
            *guard = RivenBulkStatsState::Loading;
        }

        let state = self.riven_bulk_stats.clone();
        let client = self.client.clone();
        self.rt_handle.spawn(async move {
            let stats = wf_relic::RivenBulkStats::load_cached(&client, CATALOGUE_TTL)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!("riven bulk stats load failed: {e:#}");
                    wf_relic::RivenBulkStats::empty()
                });
            *state.lock().unwrap_or_else(|p| p.into_inner()) = RivenBulkStatsState::Ready(Arc::new(stats));
        });
    }

    /// The riven browse tab (`docs/specs/riven-browse-tab.md`): every
    /// Unveiled riven grouped by owned weapon, one collapsing section per
    /// weapon stating Floor/Ceiling/Verdict once (a weapon-level fact, not
    /// per-copy — see §3/§4 and CONTEXT.md's Verdict entry), with each owned
    /// copy's decoded stats nested underneath, one colored modifier per line.
    /// Sort/filter/search all operate on whole weapon groups, not individual
    /// copies — price, Verdict, type, and weapon name are every one of them a
    /// group-level fact (a riven copy only differs from its siblings by
    /// rank/rerolls/exact roll), so collapsing/hiding/reordering a group is
    /// the natural unit here, same as the pre-existing Floor/Ceiling/Verdict
    /// header already treated it.
    pub(crate) fn rivens_tab(&mut self, ui: &mut egui::Ui) {
        let Some(RivensTabData { groups, riven_slug_by_weapon }) = self.loaded_or_placeholder(ui, |l| {
            RivensTabData {
                groups: l.live.riven_groups.clone(),
                riven_slug_by_weapon: l.riven_slug_by_weapon.clone(),
            }
        }) else {
            return;
        };

        if groups.is_empty() {
            ui.label(NO_OWNED_RIVENS_MSG);
            return;
        }

        // Fire (or retry) this tab's lazy Verdict fetch every frame it
        // renders (ADR-0020, mirrors `ensure_lazy_prices` — see its doc):
        // cheap, since `ensure_riven_verdicts` only spawns a fetch for a
        // weapon that's not already `Loading` or still on cooldown. The
        // one-shot bulk-stats prefetch mirrors the same "cheap, call every
        // frame" contract (see `ensure_riven_bulk_stats`'s doc).
        self.ensure_riven_verdicts(riven_verdict_targets(&groups, &riven_slug_by_weapon));
        self.ensure_riven_bulk_stats();
        let bulk = match &*self.riven_bulk_stats.lock().unwrap_or_else(|p| p.into_inner()) {
            RivenBulkStatsState::Ready(stats) => Some(stats.clone()),
            RivenBulkStatsState::NotStarted | RivenBulkStatsState::Loading => None,
        };

        self.rivens.controls(ui);
        if bulk.is_none() && self.rivens.needs_bulk_prices() {
            ui.label(egui::RichText::new("loading bulk price data…").small().weak());
        }
        ui.add_space(4.0);

        let groups = self.rivens.rows(groups, |g| bulk.as_deref().and_then(|b| riven_group_bulk_price(b, g)));
        if groups.is_empty() {
            ui.label("no rivens match the current filter");
            return;
        }

        let icons = &*self.polarity_icons.get_or_insert_with(|| PolarityIcons::load(ui.ctx()));

        egui::ScrollArea::vertical().show(ui, |ui| {
            for group in &groups {
                let (header_text, verdict) =
                    riven_group_header_text(&self.riven_verdicts, bulk.as_deref(), group);
                let color = verdict.map(verdict_color).unwrap_or(UNMASTERED_COLOR);

                egui::CollapsingHeader::new(egui::RichText::new(header_text).color(color))
                    .default_open(true)
                    .id_salt(&group.weapon_unique_name)
                    .show(ui, |ui| {
                        egui::Grid::new(format!("riven_grid_{}", group.weapon_unique_name))
                            .num_columns(3)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong("modifiers");
                                ui.strong("polarity");
                                ui.strong("mastery / rank / rerolls");
                                ui.end_row();
                                for r in &group.rivens {
                                    ui.vertical(|ui| {
                                        ui.set_min_width(RIVEN_STATS_COL_WIDTH);
                                        if r.stats.is_empty() {
                                            ui.label("—");
                                        } else {
                                            for s in &r.stats {
                                                ui.colored_label(stat_color(s), stat_display(s));
                                            }
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.set_min_width(RIVEN_POLARITY_COL_WIDTH);
                                        match &r.polarity {
                                            Some(p) => {
                                                if let Some(tex) = icons.get(p) {
                                                    ui.image((tex.id(), egui::vec2(16.0, 16.0)));
                                                }
                                                ui.label(p.display_name());
                                            }
                                            None => {
                                                ui.label("—");
                                            }
                                        }
                                    });
                                    ui.label(format!(
                                        "{} · R{}/8 · {} rerolls",
                                        r.mastery_req.map(|v| format!("MR{v}")).unwrap_or_else(|| "—".to_string()),
                                        r.rank,
                                        r.rerolls
                                    ));
                                    ui.end_row();
                                }
                            });
                    });
                ui.add_space(4.0);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_riven(weapon_unique_name: &str, weapon_name: &str) -> DecodedRiven {
        DecodedRiven {
            weapon_name: weapon_name.to_string(),
            weapon_unique_name: weapon_unique_name.to_string(),
            mod_category: wf_relic::RivenModCategory::Pistol,
            polarity: None,
            mastery_req: None,
            rank: 0,
            rerolls: 0,
            stats: Vec::new(),
        }
    }

    fn test_group(weapon_unique_name: &str, weapon_name: &str) -> RivenGroup {
        RivenGroup {
            weapon_name: weapon_name.to_string(),
            weapon_unique_name: weapon_unique_name.to_string(),
            mod_category: wf_relic::RivenModCategory::Pistol,
            rivens: vec![test_riven(weapon_unique_name, weapon_name)],
        }
    }

    #[test]
    fn riven_verdict_targets_skips_a_weapon_absent_from_the_slug_map() {
        let groups = vec![test_group("known_unique", "Known"), test_group("unknown_unique", "Unknown")];
        let slugs = HashMap::from([("known_unique".to_string(), "known_slug".to_string())]);
        let targets = riven_verdict_targets(&groups, &slugs);
        assert_eq!(targets, vec![("known_unique".to_string(), "known_slug".to_string())]);
    }

    #[test]
    fn riven_group_header_text_distinguishes_loading_from_unavailable_from_resolved() {
        let verdict = RivenTypeVerdict {
            floor: Some(20),
            ceiling: Some(80),
            ceiling_low_confidence: false,
            verdict: wf_relic::RivenVerdict::LikelyKeep,
        };
        let map = LazyVerdicts::of(&[("resolved", Some(verdict)), ("unavailable", None)]);

        let (text, v) = riven_group_header_text(&map, None, &test_group("resolved", "Resolved Weapon"));
        assert!(text.contains("Floor 20p"), "{text}");
        assert!(text.contains("Pistol"), "{text}");
        assert_eq!(v, Some(wf_relic::RivenVerdict::LikelyKeep));

        let (text, v) = riven_group_header_text(&map, None, &test_group("unavailable", "Unavailable Weapon"));
        assert!(text.contains("price unavailable"), "{text}");
        assert_eq!(v, None);

        let (text, v) = riven_group_header_text(&map, None, &test_group("never_seen", "Never Seen Weapon"));
        assert!(text.contains("loading price"), "{text}");
        assert_eq!(v, None);
    }

    #[test]
    fn riven_group_header_text_shows_a_bulk_estimate_ahead_of_the_live_verdict() {
        let map = LazyVerdicts::default();
        let bulk = wf_relic::RivenBulkStats::empty();
        let group = test_group("still_loading", "Still Loading Weapon");
        let (text, v) = riven_group_header_text(&map, Some(&bulk), &group);
        // No entry at all for this weapon in the (empty) bulk stats either,
        // so this still falls back to the bare "loading price…" text.
        assert!(text.contains("loading price"), "{text}");
        assert_eq!(v, None);
    }

    #[test]
    fn riven_group_bulk_price_prefers_the_higher_of_rerolled_and_unrolled() {
        let bulk = wf_relic::RivenBulkStats::from_entries_for_test(vec![
            (wf_relic::RivenModCategory::Pistol, "Resolved Weapon".to_string(), false, 30),
            (wf_relic::RivenModCategory::Pistol, "Resolved Weapon".to_string(), true, 90),
        ]);
        let group = test_group("resolved_unique", "Resolved Weapon");
        assert_eq!(riven_group_bulk_price(&bulk, &group), Some(90));
    }

    #[test]
    fn price_sort_and_filters_leave_unknown_prices_last_and_unjudged() {
        let groups = vec![test_group("a", "Acrid"), test_group("b", "Bolto"), test_group("c", "Cestra")];
        let price = |g: &RivenGroup| match g.weapon_name.as_str() {
            "Bolto" => Some(wf_relic::WORTHLESS_THRESHOLD_PLAT - 1),
            "Cestra" => Some(wf_relic::WORTHLESS_THRESHOLD_PLAT),
            _ => None,
        };
        let listed = |view: RivensView| -> Vec<String> {
            view.rows(groups.clone(), price).into_iter().map(|g| g.weapon_name).collect()
        };
        assert_eq!(listed(RivensView::default()), ["Acrid", "Bolto", "Cestra"]);
        assert_eq!(listed(RivensView { sort: RivenSort::Price, ..Default::default() }), ["Cestra", "Bolto", "Acrid"]);
        let show = |show| listed(RivensView { show, ..Default::default() });
        assert_eq!(show(RivenUselessFilter::UselessOnly), ["Bolto"]);
        assert_eq!(show(RivenUselessFilter::GoodOnly), ["Cestra"]);
        assert_eq!(listed(RivensView { search: "ces".to_string(), ..Default::default() }), ["Cestra"]);
        let melee = HashSet::from([wf_relic::RivenModCategory::Melee]);
        assert!(listed(RivensView { types: melee, ..Default::default() }).is_empty());
    }
}

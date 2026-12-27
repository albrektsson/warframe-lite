//! The Rivens tab (`docs/specs/riven-browse-tab.md`).

use crate::*;

/// Per-request timeout for Riven Verdicts, wider than
/// [`wf_relic::PriceOpts::default`]'s 2.5s: `RivenMarketClient::auctions_for`
/// waits its turn under its own rate limiter (ADR-0020, ~15 req/min) before
/// sending, and that shouldn't count as a timeout. Not sized for every queue
/// depth — [`lazy`]'s retries cover the rest.
pub(crate) const RIVEN_VERDICT_FETCH_TIMEOUT: Duration = Duration::from_secs(6);

/// Shown when no Unveiled riven has been scanned. Rivens only ever come from a
/// memory scan (ADR-0001, ADR-0003).
const NO_OWNED_RIVENS_MSG: &str =
    "No rivens scanned yet. Use Scan Memory in Settings once you have an unveiled riven.";

/// Minimum width of the stats, so that what follows lines up for every weapon.
const STATS_WIDTH: f32 = 260.0;

const POLARITY_WIDTH: f32 = 110.0;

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
enum RivenSort {
    Price,
    Name,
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
/// Verdict fetch (ADR-0020), for the groups on screen. A weapon absent from `riven_slug_by_weapon` (not in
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

/// What rivens like the owned ones sold for lately: rerolled or not, and if both
/// are owned, whichever sold for more. If there were no such sales, what the
/// others went for.
pub(crate) fn riven_group_bulk_price(bulk: &wf_relic::RivenBulkStats, group: &RivenGroup) -> Option<u32> {
    let sold = |rerolled| bulk.median_plat(group.mod_category, &group.weapon_name, rerolled);
    let owned = |rerolled| group.rivens.iter().any(|riven| (riven.rerolls > 0) == rerolled);
    let like_owned = [false, true].into_iter().filter(|rerolled| owned(*rerolled)).filter_map(sold).max();
    like_owned.or_else(|| [false, true].into_iter().filter_map(sold).max())
}

/// What is known about selling rivens for one weapon.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RivenPrice {
    /// Today's listings.
    listed: Lazy<RivenTypeVerdict>,
    /// What they sold for lately.
    sold: Option<u32>,
}

impl RivenPrice {
    /// What one is likely to bring: no more than others ask today, whatever
    /// a few sold for before.
    fn plat(&self) -> Option<u32> {
        let listed = match self.listed {
            Lazy::Ready(Some(listed)) => listed.floor,
            _ => None,
        };
        self.sold.into_iter().chain(listed).min()
    }

    /// Whether they are worth keeping, by today's listings if there are enough
    /// of them, or else by past sales. `None` if neither says.
    fn is_good(&self) -> Option<bool> {
        match self.listed {
            Lazy::Ready(Some(RivenTypeVerdict { verdict: RivenVerdict::LikelyKeep, .. })) => Some(true),
            Lazy::Ready(Some(RivenTypeVerdict { verdict: RivenVerdict::LikelyDissolve, .. })) => Some(false),
            _ => self.sold.map(|plat| plat >= wf_relic::WORTHLESS_THRESHOLD_PLAT),
        }
    }

    fn estimate(&self) -> String {
        match (self.plat(), self.listed) {
            (Some(plat), _) => format!("~{plat}p"),
            (None, Lazy::Loading) => "…".to_string(),
            (None, _) => "no price".to_string(),
        }
    }

    /// Where the estimate comes from.
    fn details(&self) -> String {
        let sold = self.sold.map(|plat| format!("Rivens for this weapon sold for about {plat}p lately."));
        let listed = match self.listed {
            Lazy::Loading => "Looking up today's listings…".to_string(),
            Lazy::Ready(Some(RivenTypeVerdict { floor: Some(floor), ceiling, .. })) => match ceiling {
                Some(ceiling) if ceiling > floor => format!("Listed today from {floor}p up to {ceiling}p."),
                _ => format!("Listed today from {floor}p."),
            },
            Lazy::Ready(_) => "None are listed today.".to_string(),
        };
        sold.into_iter().chain([listed]).collect::<Vec<_>>().join(" ")
    }
}

/// The stats of a weapon's only riven, or how many there are.
fn summary(group: &RivenGroup) -> String {
    match group.rivens.as_slice() {
        [riven] => riven.stats.iter().map(stat_display).collect::<Vec<_>>().join(", "),
        rivens => format!("{} rivens", rivens.len()),
    }
}

/// The tab's controls.
pub(crate) struct RivensView {
    search: String,
    /// `None` for every type.
    category: Option<wf_relic::RivenModCategory>,
    /// Only the good ones, or only the useless ones.
    good: Option<bool>,
    sort: RivenSort,
}

impl Default for RivensView {
    fn default() -> Self {
        Self { search: String::new(), category: None, good: None, sort: RivenSort::Price }
    }
}

impl RivensView {
    fn controls(&mut self, ui: &mut egui::Ui) {
        search_ui(ui, &mut self.search, "Filter by weapon or stat");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.category, None, "All types");
            for category in RIVEN_MOD_CATEGORIES {
                ui.selectable_value(&mut self.category, Some(category), riven_mod_category_label(category));
            }
        });
        ui.horizontal_wrapped(|ui| {
            choices_ui(ui, &mut self.good, &[(None, "All"), (Some(true), "Good"), (Some(false), "Useless")]);
            ui.separator();
            ui.label("Sort:");
            choices_ui(ui, &mut self.sort, &[(RivenSort::Price, "Price"), (RivenSort::Name, "A to Z")]);
        });
    }

    /// The weapons to list, with their prices. One without a price is neither
    /// good nor useless, and sorts last by price. `groups` arrive alphabetical.
    fn rows(
        &self,
        groups: Vec<RivenGroup>,
        price: impl Fn(&RivenGroup) -> RivenPrice,
    ) -> Vec<(RivenGroup, RivenPrice)> {
        let words = words_of(&self.search);
        let mut rows: Vec<_> = groups
            .into_iter()
            .filter(|group| self.category.is_none_or(|category| group.mod_category == category))
            .filter(|group| {
                group.rivens.iter().any(|riven| {
                    let stats: Vec<String> = riven.stats.iter().map(|s| stat_tag_label(&s.tag)).collect();
                    names_it(&words, &format!("{} {}", group.weapon_name, stats.join(" ")))
                })
            })
            .map(|group| {
                let price = price(&group);
                (group, price)
            })
            .filter(|(_, price)| self.good.is_none() || price.is_good() == self.good)
            .collect();
        if self.sort == RivenSort::Price {
            rows.sort_by_key(|(_, price)| std::cmp::Reverse(price.plat()));
        }
        rows
    }
}

/// The owned rivens for one weapon.
fn copies_ui(ui: &mut egui::Ui, group: &RivenGroup, icons: &PolarityIcons) {
    egui::Grid::new(("riven_copies", &group.weapon_unique_name)).num_columns(3).striped(true).show(ui, |ui| {
        for riven in &group.rivens {
            ui.vertical(|ui| {
                ui.set_min_width(STATS_WIDTH);
                for stat in &riven.stats {
                    ui.colored_label(stat_color(stat), stat_display(stat));
                }
            });
            ui.horizontal(|ui| {
                ui.set_min_width(POLARITY_WIDTH);
                if let Some(polarity) = &riven.polarity {
                    if let Some(icon) = icons.get(polarity) {
                        ui.image((icon.id(), egui::vec2(16.0, 16.0)));
                    }
                    ui.label(polarity.display_name());
                }
            });
            let mastery = riven.mastery_req.map(|rank| format!("needs mastery rank {rank}, ")).unwrap_or_default();
            ui.label(format!("{mastery}rank {} of 8, {} rerolls", riven.rank, riven.rerolls));
            ui.end_row();
        }
    });
}

impl BrowseApp {
    /// [`Self::ensure_lazy_prices`] for the Rivens tab's Verdicts (ADR-0020);
    /// `needed` comes from [`riven_verdict_targets`]. Uses the shared
    /// `riven_market` rather than a fresh client, since its rate limiter must
    /// persist across calls.
    pub(crate) fn ensure_riven_verdicts(&self, ctx: &egui::Context, needed: Vec<(String, String)>) {
        let ctx = ctx.clone();
        let market = self.riven_market.clone();
        let platform = self.market_platform.clone();
        self.riven_verdicts.ensure(&self.rt_handle, needed, |due, landing| async move {
            let cache = wf_relic::riven_price_cache(&platform);
            let opts = wf_relic::PriceOpts {
                fetch_timeout: RIVEN_VERDICT_FETCH_TIMEOUT,
                ..wf_relic::PriceOpts::default()
            };
            let (cache_ref, market) = (&cache, &market);
            let lookup = |slug: String| async move {
                wf_relic::cached_riven_verdict_status(cache_ref, market, &slug, opts).await
            };
            lazy::fetch_batch(due, lookup, |key, slug, verdict, status| {
                let age = cache.get(slug).map_or(Duration::ZERO, |price| price.age());
                landing.land(key, verdict, status, age);
                ctx.request_repaint();
            })
            .await;
            cache.save();
        });
    }

    /// Fire the Rivens tab's one-shot bulk-stats prefetch (see
    /// [`RivenBulkStatsState`]) the first time it's called this session;
    /// every later call is a cheap no-op lock-check. Called every frame
    /// [`Self::rivens_tab`] renders, same unconditional-but-cheap pattern as
    /// [`Self::ensure_riven_verdicts`]/[`Self::ensure_lazy_prices`].
    pub(crate) fn ensure_riven_bulk_stats(&self, ctx: &egui::Context) {
        {
            let mut guard = self.riven_bulk_stats.lock().unwrap_or_else(|p| p.into_inner());
            if !matches!(&*guard, RivenBulkStatsState::NotStarted) {
                return;
            }
            *guard = RivenBulkStatsState::Loading;
        }

        let ctx = ctx.clone();
        let state = self.riven_bulk_stats.clone();
        let client = self.client.clone();
        self.rt_handle.spawn(async move {
            let stats = wf_relic::RivenBulkStats::load_cached(&client)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!("riven bulk stats load failed: {e:#}");
                    wf_relic::RivenBulkStats::empty()
                });
            *state.lock().unwrap_or_else(|p| p.into_inner()) = RivenBulkStatsState::Ready(Arc::new(stats));
            ctx.request_repaint();
        });
    }

    /// Every unveiled riven by weapon (`docs/specs/riven-browse-tab.md`): price
    /// and verdict are facts about a weapon, not about one roll.
    pub(crate) fn rivens_tab(&mut self, ui: &mut egui::Ui) {
        let Some((groups, slugs)) =
            self.loaded_or_placeholder(ui, |l| (l.live.riven_groups.clone(), l.riven_slug_by_weapon.clone()))
        else {
            return;
        };
        self.rivens.controls(ui);
        ui.add_space(4.0);
        if groups.is_empty() {
            ui.label(NO_OWNED_RIVENS_MSG);
            return;
        }

        self.ensure_riven_bulk_stats(ui.ctx());
        let sold = match &*self.riven_bulk_stats.lock().unwrap_or_else(|p| p.into_inner()) {
            RivenBulkStatsState::Ready(stats) => Some(stats.clone()),
            RivenBulkStatsState::NotStarted | RivenBulkStatsState::Loading => None,
        };
        let rows = self.rivens.rows(groups, |group| RivenPrice {
            listed: if slugs.contains_key(&group.weapon_unique_name) {
                self.riven_verdicts.get(&group.weapon_unique_name)
            } else {
                Lazy::Ready(None)
            },
            sold: sold.as_deref().and_then(|sold| riven_group_bulk_price(sold, group)),
        });
        if rows.is_empty() {
            ui.label("No rivens match these filters.");
            return;
        }

        let icons = &*self.polarity_icons.get_or_insert_with(|| PolarityIcons::load(ui.ctx()));
        let only_one = rows.len() == 1;
        let mut on_screen = Vec::new();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (group, price) in rows {
                let head = |ui: &mut egui::Ui| {
                    ui.weak(riven_mod_category_label(group.mod_category));
                    summary_and_right(ui, &summary(&group), |ui| {
                        match price.is_good() {
                            Some(true) => ui.colored_label(MASTERED_COLOR, "Good"),
                            Some(false) => ui.colored_label(NEGATIVE_COLOR, "Useless"),
                            None => ui.weak("Can't tell"),
                        };
                        ui.label(price.estimate());
                    });
                };
                let visible = list_row(ui, ("riven", &group.weapon_unique_name), only_one, &group.weapon_name, head, |ui| {
                    ui.label(price.details());
                    copies_ui(ui, &group, icons);
                });
                if visible {
                    on_screen.push(group);
                }
            }
        });
        self.ensure_riven_verdicts(ui.ctx(), riven_verdict_targets(&on_screen, &slugs));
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

    fn listed(floor: u32, ceiling: u32, verdict: RivenVerdict) -> Lazy<RivenTypeVerdict> {
        Lazy::Ready(Some(RivenTypeVerdict {
            floor: Some(floor),
            ceiling: Some(ceiling),
            ceiling_low_confidence: false,
            verdict,
        }))
    }

    #[test]
    fn a_price_says_where_it_comes_from() {
        let price = RivenPrice { listed: listed(20, 80, RivenVerdict::LikelyKeep), sold: Some(50) };
        assert_eq!((price.estimate(), price.is_good()), ("~20p".to_string(), Some(true)));
        assert_eq!(
            price.details(),
            "Rivens for this weapon sold for about 50p lately. Listed today from 20p up to 80p."
        );
        let price = RivenPrice { sold: None, ..price };
        assert_eq!(price.estimate(), "~20p");
        let unknown = |listed| RivenPrice { listed, sold: None };
        assert_eq!((unknown(Lazy::Loading).estimate(), unknown(Lazy::Loading).is_good()), ("…".to_string(), None));
        assert_eq!(unknown(Lazy::Ready(None)).estimate(), "no price");
    }

    #[test]
    fn past_sales_decide_until_todays_listings_do() {
        let good = |listed| RivenPrice { listed, sold: Some(wf_relic::WORTHLESS_THRESHOLD_PLAT) }.is_good();
        assert_eq!(good(Lazy::Loading), Some(true));
        assert_eq!(good(listed(1, 2, RivenVerdict::InsufficientData)), Some(true));
        assert_eq!(good(listed(1, 2, RivenVerdict::LikelyDissolve)), Some(false));
    }

    #[test]
    fn past_sales_count_for_rivens_like_the_owned_ones() {
        let entry = |weapon: &str, rerolled, plat| (wf_relic::RivenModCategory::Pistol, weapon.to_string(), rerolled, plat);
        let sold = wf_relic::RivenBulkStats::from_entries_for_test(vec![
            entry("Acrid", false, 30),
            entry("Acrid", true, 900),
            entry("Bolto", true, 90),
        ]);
        let mut acrid = test_group("a", "Acrid");
        assert_eq!(riven_group_bulk_price(&sold, &acrid), Some(30));
        acrid.rivens[0].rerolls = 3;
        assert_eq!(riven_group_bulk_price(&sold, &acrid), Some(900));
        assert_eq!(riven_group_bulk_price(&sold, &test_group("b", "Bolto")), Some(90), "none sold unrolled");
        assert_eq!(riven_group_bulk_price(&sold, &test_group("c", "Cestra")), None);
    }

    #[test]
    fn filters_leave_out_what_has_no_price_and_sorting_puts_it_last() {
        let mut groups = vec![test_group("a", "Acrid"), test_group("b", "Bolto"), test_group("c", "Cestra")];
        groups[0].rivens[0].stats = vec![wf_relic::DecodedStat {
            tag: "WeaponCritChanceMod".to_string(),
            value: 90.0,
            is_positive: true,
            is_multiplier: false,
            is_non_percentage: false,
        }];
        let sold = |g: &RivenGroup| match g.weapon_name.as_str() {
            "Bolto" => Some(wf_relic::WORTHLESS_THRESHOLD_PLAT - 1),
            "Cestra" => Some(wf_relic::WORTHLESS_THRESHOLD_PLAT),
            _ => None,
        };
        let names = |view: RivensView| -> Vec<String> {
            let price = |g: &RivenGroup| RivenPrice { listed: Lazy::Loading, sold: sold(g) };
            view.rows(groups.clone(), price).into_iter().map(|(g, _)| g.weapon_name).collect()
        };
        assert_eq!(names(RivensView::default()), ["Cestra", "Bolto", "Acrid"]);
        assert_eq!(names(RivensView { sort: RivenSort::Name, ..Default::default() }), ["Acrid", "Bolto", "Cestra"]);
        assert_eq!(names(RivensView { good: Some(false), ..Default::default() }), ["Bolto"]);
        assert_eq!(names(RivensView { good: Some(true), ..Default::default() }), ["Cestra"]);
        let search = |text: &str| names(RivensView { search: text.to_string(), ..Default::default() });
        assert_eq!(search("ces"), ["Cestra"]);
        assert_eq!(search("crit"), ["Acrid"]);
        let melee = Some(wf_relic::RivenModCategory::Melee);
        assert!(names(RivensView { category: melee, ..Default::default() }).is_empty());
        assert_eq!(summary(&groups[0]), "+90.0% Crit Chance");
    }
}

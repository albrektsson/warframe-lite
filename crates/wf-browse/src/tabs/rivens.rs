//! The Rivens tab (`docs/specs/riven-advisor.md`).

use crate::*;
use wf_data::config::RivenSettings;
use wf_relic::riven_advisor::{self as advisor, Action, Advice};
use wf_relic::riven_build::{parse_tiers, tier_score, Build};

/// Includes queueing for up to eight weapons in conservative mode.
const RIVEN_VERDICT_FETCH_TIMEOUT: Duration = Duration::from_secs(150);

/// Shown when no Unveiled riven has been scanned. Rivens only ever come from a
/// memory scan (ADR-0001, ADR-0003).
const NO_OWNED_RIVENS_MSG: &str = "No rivens scanned yet. Use Scan Memory in Settings once you have an unveiled riven.";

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

pub(crate) enum RivenBulkStatsState {
    NotStarted,
    Loading,
    Ready(Arc<wf_relic::RivenBulkStats>, bool),
}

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
        match groups
            .iter_mut()
            .find(|g| g.weapon_unique_name == riven.weapon_unique_name)
        {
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
    Tier,
    Kuva,
    Roll,
    Potential,
    Price,
    Name,
}

/// A decoded stat's display color: green for a buff, the shared
/// [`NEGATIVE_COLOR`] red for a curse — the Rivens tab's positive/negative
/// modifier coloring.
pub(crate) fn stat_color(s: &wf_relic::DecodedStat) -> egui::Color32 {
    if s.is_buff() {
        MASTERED_COLOR
    } else {
        NEGATIVE_COLOR
    }
}

/// Every distinct owned weapon with a resolvable warframe.market slug — the
/// [`BrowseApp::ensure_riven_verdicts`] input for the Rivens tab's lazy
/// Verdict fetch (ADR-0020), for the groups on screen. A weapon absent from `riven_slug_by_weapon` (not in
/// warframe.market's riven-weapon catalogue at all) is skipped — nothing to
/// query.
pub(crate) fn riven_verdict_targets<'a>(
    groups: impl IntoIterator<Item = &'a RivenGroup>,
    riven_slug_by_weapon: &HashMap<String, String>,
) -> Vec<(String, String)> {
    groups
        .into_iter()
        .filter_map(|g| {
            riven_slug_by_weapon
                .get(&g.weapon_unique_name)
                .map(|slug| (g.weapon_unique_name.clone(), slug.clone()))
        })
        .collect()
}

pub(crate) struct RivensView {
    tier_input: String,
    import_status: String,
    search: String,
    category: Option<wf_relic::RivenModCategory>,
    action: Option<Action>,
    sort: RivenSort,
    protected_only: bool,
    seeded: bool,
}
impl Default for RivensView {
    fn default() -> Self {
        Self {
            tier_input: String::new(),
            import_status: String::new(),
            search: String::new(),
            category: None,
            action: None,
            sort: RivenSort::Roll,
            protected_only: false,
            seeded: false,
        }
    }
}
struct Row<'a> {
    group: &'a RivenGroup,
    index: usize,
    advice: Advice,
    listed: Lazy<Arc<RivenListings>>,
    current: bool,
}
impl Row<'_> {
    fn listing(&self) -> Option<&RivenListings> {
        match &self.listed {
            Lazy::Ready(Some(v)) => Some(v),
            _ => None,
        }
    }
    fn price(&self) -> Option<u32> {
        self.advice
            .estimate
            .map(|e| e.median)
            .or(self.advice.sold)
            .or_else(|| self.listing()?.median)
    }
    fn headline(&self) -> String {
        if let Some(e) = self.advice.estimate {
            format!("{}ask ~{}p", if self.current { "" } else { "Cached " }, e.median)
        } else if let Some(v) = self.advice.sold {
            format!("Sales {v}p")
        } else if let Some(v) = self.price() {
            format!("Market {v}p")
        } else if matches!(self.listed, Lazy::Loading) {
            "Loading…".into()
        } else {
            "No median".into()
        }
    }
    fn details(&self, ui: &mut egui::Ui, icons: &PolarityIcons, settings: &mut RivenSettings) -> bool {
        let r = &self.group.rivens[self.index];
        let a = &self.advice;
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(a.why);
            let mut protect = a.protected;
            if ui
                .checkbox(&mut protect, "Protect family")
                .on_hover_text("Keep every copy of this weapon, including after rescans.")
                .changed()
            {
                if protect {
                    settings.protected.insert(r.weapon_unique_name.clone());
                } else {
                    settings.protected.remove(&r.weapon_unique_name);
                }
                changed = true;
            }
        });
        if let Some((build, score)) = a.alternate {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    MASTERED_COLOR,
                    format!("{} scores {score}/100 on this setup", build.label()),
                );
                if ui.button("Use this build").clicked() {
                    settings.builds.insert(r.weapon_name.clone(), build.label().into());
                    changed = true;
                }
            });
        }
        if let Some((setup, score)) = a.other_setup {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} scores {score}/100 on this build", setup.title()));
                if ui.button("Use this setup").clicked() {
                    settings.setups.insert(r.weapon_name.clone(), setup.title());
                    changed = true;
                }
            });
        }
        if let Some(profile) = a.profile {
            let mut selected = settings.setups.get(&r.weapon_name).cloned();
            let old = selected.clone();
            egui::ComboBox::from_id_salt(("setup", &r.weapon_unique_name, self.index))
                .width(300.)
                .selected_text(if !a.pinned {
                    format!("Auto · {}", profile.title())
                } else {
                    profile.title()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected, None, "Auto · prefer scanned weapons");
                    for p in advisor::profiles(&r.weapon_name) {
                        ui.selectable_value(&mut selected, Some(p.title()), p.title());
                    }
                });
            if old != selected {
                changed = true;
                if let Some(title) = selected {
                    settings.setups.insert(r.weapon_name.clone(), title);
                } else {
                    settings.setups.remove(&r.weapon_name);
                }
            }
            let source = if a.owned {
                "Weapon in last scan"
            } else {
                "Weapon ownership unconfirmed"
            };
            if profile.mode.starts_with("Incarnon") {
                ui.weak(format!("{source} · assumes Incarnon is unlocked"));
            } else {
                ui.weak(source);
            }
            if let Some(h) = &profile.handling {
                let mut traits = vec![if h.projectile { "Projectile" } else { "Non-projectile" }];
                if !h.trigger.is_empty() {
                    traits.push(&h.trigger);
                }
                if !profile.mode.starts_with("Incarnon") {
                    if h.single_shot {
                        traits.push("Single round");
                    }
                    if h.slow_reload {
                        traits.push("Slow reload");
                    }
                }
                ui.weak(traits.join(" · "));
            }
            let usage = profile
                .usage
                .map(|v| format!(" · 2025 variant usage {v:.3}%"))
                .unwrap_or_default();
            ui.label(format!(
                "Potential {}/100 · {}% crit ×{} · {}% status{usage}",
                profile.potential(),
                profile.crit,
                profile.multiplier,
                profile.status
            ));
        }
        if let Some(b) = a.build {
            let mut chosen = settings.builds.get(&r.weapon_name).cloned();
            let old = chosen.clone();
            egui::ComboBox::from_id_salt(("build", &r.weapon_unique_name, self.index))
                .selected_text(if old.is_some() {
                    b.label().to_string()
                } else {
                    format!("Auto · {}", b.label())
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut chosen, None, "Auto");
                    for option in Build::options(r) {
                        ui.selectable_value(&mut chosen, Some(option.label().to_owned()), option.label());
                    }
                });
            if chosen != old {
                changed = true;
                if let Some(choice) = chosen {
                    settings.builds.insert(r.weapon_name.clone(), choice);
                } else {
                    settings.builds.remove(&r.weapon_name);
                }
            }
            ui.label(format!(
                "Aim for {} · Possible negative — {}",
                b.targets(r),
                b.negative(r)
            ));
            ui.label(format!(
                "Next cycle {} Kuva · {} with one locked trait",
                a.cost, a.lock_cost
            ));
            if let Some(v) = a.priority {
                ui.strong(format!(
                    "Kuva priority {v}/100 · {}",
                    if v >= 75 {
                        "High"
                    } else if v >= 55 {
                        "Medium"
                    } else {
                        "Low"
                    }
                ));
                if r.rerolls == 0 {
                    ui.weak("Check unrolled offers before spending Kuva.");
                }
            } else if a.roll.is_some() {
                ui.weak("No Kuva investment recommended for this setup.");
            }
        }
        if let Some(tier) = &a.tier {
            ui.label(format!("Imported community tier {tier}"));
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(polarity) = &r.polarity {
                if let Some(icon) = icons.get(polarity) {
                    ui.image((icon.id(), egui::vec2(16., 16.)));
                }
                ui.label(polarity.display_name());
            }
            if let Some(mr) = r.mastery_req {
                ui.label(format!("MR {mr}"));
            }
            ui.label(format!("Rank {}/8 · {} rerolls", r.rank, r.rerolls));
        });
        for (i, stat) in r.stats.iter().enumerate() {
            let mut text = advisor::display(stat, 1.);
            if (0..8).contains(&r.rank) {
                text.push_str(&format!(
                    "   →   ≈ {} at rank 8",
                    advisor::display(stat, 9. / (r.rank + 1) as f64)
                ));
            }
            if let Some(m) = a.modifiers.get(i) {
                let precision = if stat.deviation.is_none() { "≈" } else { "" };
                let grade = m.grade(stat);
                let magnitude = if let Some(q) = m.deviation {
                    format!("{precision}{grade} ({q:+.1}% vs nominal)")
                } else {
                    "uncertain".to_owned()
                };
                text.push_str(&format!(" · strength {magnitude} · {:+.1} points", m.points));
            }
            ui.colored_label(stat_color(stat), text);
        }
        if let Some(score) = a.roll {
            let synergy = if a.synergy {
                " · paired critical bonuses +6"
            } else {
                ""
            };
            ui.label(format!("Roll {score}/100{synergy} · Keep starts at 65"));
            ui.weak("Strength grades measure magnitude. Smaller penalties grade higher. Points measure build fit.");
        }
        ui.separator();
        if let Some(v) = a.sold {
            let state = if r.rerolls > 0 { "rerolled" } else { "unrolled" };
            let pop = a
                .popularity
                .map(|v| format!(" · relative trade popularity {v}"))
                .unwrap_or_default();
            ui.label(format!(
                "Historical PC median for {state} {} Rivens {v}p{pop}",
                r.weapon_name
            ));
        }
        if let Some(l) = self.listing() {
            if let (Some(f), Some(c)) = (l.floor, l.ceiling) {
                let median = l
                    .median
                    .map(|v| format!(" · median {v}p across {} listings", l.sample))
                    .unwrap_or_default();
                let confidence = if l.ceiling_low_confidence {
                    " · thin market"
                } else {
                    ""
                };
                ui.label(format!(
                    "Weapon listings and bids · 10th–90th percentile {f}–{c}p{median}{confidence}"
                ));
            } else {
                ui.weak("No recent listing prices.");
            }
        } else {
            ui.weak(if matches!(self.listed, Lazy::Loading) {
                "Checking listings…"
            } else {
                "Listings unavailable."
            });
        }
        if let Some(l) = self.listing() {
            if !self.current {
                ui.weak("Cached prices may be stale.");
            }
            if let Some(e) = a.estimate {
                let kind = if e.exact {
                    "same bonuses and penalties"
                } else {
                    "two shared bonuses and matching penalties"
                };
                ui.strong(format!(
                    "Estimated ask {}p · middle range {}–{}p · {} confidence",
                    e.median,
                    e.low,
                    e.high,
                    e.confidence()
                ));
                ui.label(format!(
                    "{} offers with {kind} and matching reroll status. Ignores rank and stat magnitudes.",
                    e.count
                ));
            } else {
                ui.weak("Too few comparable offers for a roll estimate.");
            }
            history_ui(ui, l);
        }
        if a.conflict {
            ui.colored_label(
                egui::Color32::GOLD,
                "Wide spread or conflicting prices. Verify current offers.",
            );
        }
        ui.weak("Market figures describe other Rivens. Check this roll individually.");
        changed
    }
}
fn comparison(
    ui: &mut egui::Ui,
    row: &Row<'_>,
    settings: &RivenSettings,
    inventory: &advisor::Inventory,
    bulk: Option<&wf_relic::RivenBulkStats>,
) {
    let copies = &row.group.rivens;
    if copies.len() < 2 {
        return;
    }
    ui.collapsing(format!("Compare all {} copies", copies.len()), |ui| {
        let scores: Vec<_> = copies
            .iter()
            .map(|r| {
                inventory.assess(
                    r,
                    settings,
                    advisor::Market {
                        bulk,
                        listings: row.listing(),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let top = scores.iter().filter_map(|a| a.roll).max();
        let mut tags = std::collections::BTreeSet::new();
        for r in copies {
            for s in &r.stats {
                tags.insert(s.tag.as_str());
            }
        }
        ui.weak("Estimated rank 8 values · top roll highlighted for this setup");
        egui::ScrollArea::horizontal()
            .id_salt(("compare", row.index))
            .show(ui, |ui| {
                egui::Grid::new(("copies", row.index)).striped(true).show(ui, |ui| {
                    ui.strong("Copy");
                    for (i, r) in copies.iter().enumerate() {
                        ui.strong(format!("#{} · Rank {} · {} rerolls", i + 1, r.rank, r.rerolls));
                    }
                    ui.end_row();
                    ui.label("Roll");
                    for a in &scores {
                        if let Some(score) = a.roll {
                            let color = if Some(score) == top {
                                MASTERED_COLOR
                            } else {
                                ui.visuals().text_color()
                            };
                            ui.colored_label(color, format!("{score}/100 · {}", advisor::grade(a.roll)));
                        } else {
                            ui.weak("Unknown");
                        }
                    }
                    ui.end_row();
                    ui.label("Ask estimate");
                    for a in &scores {
                        ui.label(
                            a.estimate
                                .map_or_else(|| "—".to_string(), |e| format!("{}p · {}", e.median, e.confidence())),
                        );
                    }
                    ui.end_row();
                    for tag in tags {
                        ui.label(advisor::label(tag));
                        for r in copies {
                            if let Some(s) = r.stats.iter().find(|s| s.tag == tag) {
                                ui.colored_label(
                                    stat_color(s),
                                    advisor::display_value(s, 9. / (r.rank.clamp(0, 8) + 1) as f64),
                                );
                            } else {
                                ui.weak("—");
                            }
                        }
                        ui.end_row();
                    }
                });
            });
    });
}
fn history_ui(ui: &mut egui::Ui, l: &RivenListings) {
    let (Some(&(start, first)), Some(&(end, last))) = (l.history.first(), l.history.last()) else {
        ui.weak("History starts with the next refresh containing at least five prices.");
        return;
    };
    let days = (end / 86400).saturating_sub(start / 86400);
    let change = i64::from(last) - i64::from(first);
    let title = if l.history.len() == 1 {
        format!("Listing history · first median {last}p")
    } else {
        format!("Listing history · {first}p → {last}p ({change:+}p across {days} days)")
    };
    ui.collapsing(title, |ui| {
        ui.weak("One median per observed UTC day · up to 30 observations");
        let max = l.history.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
        for &(at, v) in l.history.iter().rev() {
            let age = Duration::from_secs(wf_data::cache::now_unix().saturating_sub(at));
            ui.horizontal(|ui| {
                ui.label(wf_data::cache::format_age(age));
                ui.add(
                    egui::ProgressBar::new(v as f32 / max as f32)
                        .desired_width(200.)
                        .text(format!("{v}p")),
                );
            });
        }
    });
}

fn plan(rows: &[Row<'_>], budget: u32, locked: bool) -> Vec<(usize, u32)> {
    let mut candidates: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let a = &row.advice;
            Some((i, a.priority?, if locked { a.lock_cost } else { a.cost }))
        })
        .collect();
    candidates.sort_by_key(|&(_, v, cost)| (std::cmp::Reverse(v), cost));
    let mut remaining = budget;
    candidates
        .into_iter()
        .filter_map(|(i, _, cost)| {
            remaining = remaining.checked_sub(cost)?;
            Some((i, cost))
        })
        .collect()
}
fn dashboard(ui: &mut egui::Ui, rows: &[Row<'_>], prefs: &mut RivenSettings) -> bool {
    let mut changed = false;
    let mut count = 0;
    let mut sum = 0u64;
    for row in rows {
        if let Some(e) = row.advice.estimate.filter(|e| row.current && e.reliable()) {
            count += 1;
            sum += u64::from(e.median);
        }
    }
    let total = rows.len();
    let n = |action| rows.iter().filter(|r| r.advice.action == action).count();
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("{total} shown"));
        ui.label(format!(
            "{} keep · {} reroll · {} sell · {} check offers · {} review",
            n(Action::Keep) + n(Action::Excellent),
            n(Action::Reroll),
            n(Action::Sell),
            n(Action::CheckOffers),
            n(Action::Review)
        ));
        if prefs.show_dissolve {
            ui.label(format!("{} disposal candidates", n(Action::Dissolve)));
        }
        ui.separator();
        if count == 0 {
            ui.weak("No reliable roll estimates yet");
        } else {
            ui.label(format!("Comparable asks ≈ {sum}p · {count}/{total} priced"))
                .on_hover_text(
                    "Only fresh exact matches with moderate or higher confidence. Other copies are excluded.",
                );
        }
    });
    ui.collapsing("Kuva planner", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Budget");
            changed |= ui
                .add(egui::DragValue::new(&mut prefs.kuva_budget).speed(100).suffix(" Kuva"))
                .changed();
            changed |= ui.checkbox(&mut prefs.lock_trait, "Lock one trait (2× cost)").changed();
        });
        let selected = plan(rows, prefs.kuva_budget, prefs.lock_trait);
        let cost: u32 = selected.iter().map(|(_, v)| v).sum();
        ui.label(format!(
            "{} cycles · {cost} Kuva · {} left",
            selected.len(),
            prefs.kuva_budget - cost
        ));
        ui.weak(
            "One cycle per visible candidate in priority order. Check unrolled offers and reassess after every cycle.",
        );
        egui::ScrollArea::vertical()
            .id_salt("kuva_plan")
            .max_height(128.)
            .show(ui, |ui| {
                for (index, cost) in selected {
                    let row = &rows[index];
                    ui.label(format!(
                        "{} #{} · {cost} Kuva · priority {}/100",
                        row.group.weapon_name,
                        row.index + 1,
                        row.advice.priority.unwrap_or_default()
                    ));
                }
            });
    });
    changed
}

impl RivensView {
    fn controls(&mut self, ui: &mut egui::Ui, prefs: &mut RivenSettings) -> bool {
        search_ui(ui, &mut self.search, "Filter by weapon or stat");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.category, None, "All types");
            for category in RIVEN_MOD_CATEGORIES {
                ui.selectable_value(&mut self.category, Some(category), riven_mod_category_label(category));
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_value(&mut self.action, None, "All").clicked() {
                self.protected_only = false;
            }
            ui.toggle_value(&mut self.protected_only, "Protected");
            for a in [
                Action::Excellent,
                Action::Keep,
                Action::Reroll,
                Action::Sell,
                Action::CheckOffers,
                Action::Review,
                Action::Dissolve,
            ] {
                if a != Action::Dissolve || prefs.show_dissolve {
                    ui.selectable_value(&mut self.action, Some(a), a.label());
                }
            }
            ui.separator();
            ui.label("Sort");
            choices_ui(
                ui,
                &mut self.sort,
                &[
                    (RivenSort::Roll, "Roll"),
                    (RivenSort::Kuva, "Kuva"),
                    (RivenSort::Tier, "Community tier"),
                    (RivenSort::Potential, "Potential"),
                    (RivenSort::Price, "Price"),
                    (RivenSort::Name, "A to Z"),
                ],
            );
        });
        let mut changed = false;
        ui.collapsing("Advisor settings", |ui| {
            ui.label("Auto prefers scanned weapons. Pin Incarnon or another setup in the expanded row.");
            ui.label("Expand a copy to choose a setup for its family.");
            ui.label("Price prefers comparable asks, then matching sales, then the listing median.");
            ui.label("Kuva priority combines room for improvement with potential and optional community tiers.");
            ui.collapsing(format!("Community tiers · {} saved", prefs.tiers.len()), |ui| {
                ui.label("Paste one weapon and tier per line, separated by a comma or tab.");
                ui.weak("An exact variant overrides its family. S and A can promote weak rolls to Reroll.");
                ui.add(
                    egui::TextEdit::multiline(&mut self.tier_input)
                        .hint_text("Strun,S\nStrun Prime,A")
                        .desired_rows(4),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Merge tiers").clicked() {
                        match parse_tiers(&self.tier_input) {
                            Ok(tiers) => {
                                self.import_status = format!("Saved {} tiers.", tiers.len());
                                prefs.tiers.extend(tiers);
                                self.tier_input.clear();
                                changed = true;
                            }
                            Err(e) => self.import_status = e,
                        }
                    }
                    if ui.button("Load saved into editor").clicked() {
                        self.tier_input = prefs
                            .tiers
                            .iter()
                            .map(|(name, tier)| format!("{name},{tier}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                    }
                    if ui.button("Clear saved tiers").clicked() {
                        prefs.tiers.clear();
                        self.import_status = "Saved tiers cleared.".into();
                        changed = true;
                    }
                });
                ui.label(&self.import_status);
            });
            ui.label("Use All to load listings for visible weapons.");
            changed |= ui
                .add(egui::Slider::new(&mut prefs.keep_plat, 1..=100).text("Low price threshold (p)"))
                .changed();
            prefs.sell_plat = prefs.sell_plat.max(prefs.keep_plat);
            changed |= ui
                .add(egui::Slider::new(&mut prefs.sell_plat, prefs.keep_plat..=2000).text("Sale target (p)"))
                .changed();
            changed |= ui
                .checkbox(
                    &mut prefs.show_dissolve,
                    "Show dissolve candidates when all signals are weak",
                )
                .changed();
        });
        if !prefs.show_dissolve && self.action == Some(Action::Dissolve) {
            self.action = None;
        }
        changed
    }
    fn rows<'a>(
        &self,
        groups: &'a [RivenGroup],
        inventory: &advisor::Inventory,
        settings: &RivenSettings,
        bulk: Option<&wf_relic::RivenBulkStats>,
        lookup: impl Fn(&RivenGroup) -> (Lazy<Arc<RivenListings>>, bool, bool),
    ) -> Vec<Row<'a>> {
        let words = words_of(&self.search);
        let mut rows = Vec::new();
        for group in groups {
            if self.category.is_some_and(|c| c != group.mod_category) {
                continue;
            }
            if self.protected_only && !settings.protected.contains(&group.weapon_unique_name) {
                continue;
            }
            let (listed, current, fresh) = lookup(group);
            for (index, r) in group.rivens.iter().enumerate() {
                if !words.is_empty() {
                    let names = r
                        .stats
                        .iter()
                        .map(|s| advisor::label(&s.tag))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !names_it(&words, &format!("{} {names}", group.weapon_name)) {
                        continue;
                    }
                }
                let advice = inventory.assess(
                    r,
                    settings,
                    advisor::Market {
                        bulk,
                        bulk_current: fresh,
                        listings_current: current,
                        listings: match &listed {
                            Lazy::Ready(Some(v)) => Some(v),
                            _ => None,
                        },
                    },
                );
                if self.action.is_none_or(|a| a == advice.action) {
                    rows.push(Row {
                        group,
                        index,
                        advice,
                        listed: listed.clone(),
                        current,
                    });
                }
            }
        }
        use std::cmp::Reverse;
        match self.sort {
            RivenSort::Kuva => rows.sort_by_key(|r| Reverse(r.advice.priority)),
            RivenSort::Tier => rows.sort_by_key(|r| Reverse(r.advice.tier.as_deref().and_then(tier_score))),
            RivenSort::Roll => rows.sort_by_key(|r| Reverse(r.advice.roll)),
            RivenSort::Potential => rows.sort_by_key(|r| Reverse(r.advice.profile.map(|p| p.potential()))),
            RivenSort::Price => rows.sort_by_key(|r| Reverse(r.price())),
            RivenSort::Name => {}
        }
        rows
    }
}
impl BrowseApp {
    /// Load valuations for visible Riven groups.
    pub(crate) fn ensure_riven_verdicts(&self, ctx: &egui::Context, needed: Vec<(String, String)>) {
        let ctx = ctx.clone();
        let market = self.riven_market.clone();
        let platform = self.market_platform.clone();
        self.riven_verdicts
            .ensure(&self.rt_handle, needed, |due, landing| async move {
                let cache = wf_relic::riven_price_cache(&platform);
                for (key, slug) in &due {
                    if let Some(price) = cache.get(slug) {
                        landing.preview(key, Some(Arc::new(price.value)));
                    }
                }
                ctx.request_repaint();
                let opts = wf_relic::PriceOpts {
                    fetch_timeout: RIVEN_VERDICT_FETCH_TIMEOUT,
                    fresh_ttl: wf_relic::SIX_HOURS,
                };
                let (cache_ref, market) = (&cache, &market);
                let lookup = |slug: String| async move {
                    wf_relic::cached_riven_verdict_status(cache_ref, market, &slug, opts).await
                };
                lazy::fetch_batch(due, lookup, |key, slug, verdict, status| {
                    let age = cache.get(slug).map_or(Duration::ZERO, |price| price.age());
                    landing.land(
                        key,
                        verdict.map(Arc::new),
                        status,
                        wf_relic::SIX_HOURS.saturating_sub(age),
                    );
                    ctx.request_repaint();
                })
                .await;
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
            let (stats, fresh) = wf_relic::RivenBulkStats::load_cached_with_origin(&client)
                .await
                .map(|(stats, origin)| (stats, !matches!(origin, wf_data::cache::Origin::StaleCache { .. })))
                .unwrap_or_else(|e| {
                    tracing::warn!("riven bulk stats load failed: {e:#}");
                    (wf_relic::RivenBulkStats::empty(), false)
                });
            *state.lock().unwrap_or_else(|p| p.into_inner()) = RivenBulkStatsState::Ready(Arc::new(stats), fresh);
            ctx.request_repaint();
        });
    }

    pub(crate) fn rivens_tab(&mut self, ui: &mut egui::Ui) {
        let Some((groups, slugs, inventory)) = self.loaded_or_placeholder(ui, |l| {
            (
                l.live.riven_groups.clone(),
                l.riven_slug_by_weapon.clone(),
                l.live.advisor.clone(),
            )
        }) else {
            return;
        };
        if self.rivens.controls(ui, &mut self.config.riven_advisor) {
            self.save_config_only();
        }
        ui.add_space(4.0);
        if groups.is_empty() {
            ui.label(NO_OWNED_RIVENS_MSG);
            return;
        }

        if !self.rivens.seeded {
            self.rivens.seeded = true;
            let prices = self.riven_verdicts.clone();
            let platform = self.market_platform.clone();
            let slugs = slugs.clone();
            let ctx = ui.ctx().clone();
            self.rt_handle.spawn_blocking(move || {
                let cache = wf_relic::riven_price_cache(&platform);
                for (key, slug) in slugs.iter() {
                    if let Some(entry) = cache.get(slug) {
                        let remaining = wf_relic::SIX_HOURS.saturating_sub(entry.age());
                        prices.seed(key.clone(), Arc::new(entry.value), remaining);
                    }
                }
                ctx.request_repaint();
            });
        }
        if self.market_platform == "pc" {
            self.ensure_riven_bulk_stats(ui.ctx());
        }
        let (sold, fresh) = match &*self.riven_bulk_stats.lock().unwrap_or_else(|p| p.into_inner()) {
            RivenBulkStatsState::Ready(stats, fresh) => (Some(stats.clone()), *fresh),
            RivenBulkStatsState::NotStarted | RivenBulkStatsState::Loading => (None, false),
        };
        let rows = self.rivens.rows(
            &groups,
            &inventory,
            &self.config.riven_advisor,
            sold.as_deref(),
            |group| {
                if slugs.contains_key(&group.weapon_unique_name) {
                    let key = &group.weapon_unique_name;
                    (self.riven_verdicts.get(key), self.riven_verdicts.is_fresh(key), fresh)
                } else {
                    (Lazy::Ready(None), false, false)
                }
            },
        );
        if rows.is_empty() {
            ui.label("No rivens match these filters.");
            return;
        }

        if dashboard(ui, &rows, &mut self.config.riven_advisor) {
            self.save_config_only();
        }
        let icons = &*self.polarity_icons.get_or_insert_with(|| PolarityIcons::load(ui.ctx()));
        let only_one = rows.len() == 1;
        let mut on_screen = std::collections::HashSet::new();
        let mut changed = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for row in rows {
                let group = row.group;
                let a = &row.advice;
                let r = &group.rivens[row.index];
                let title = if group.rivens.len() == 1 {
                    group.weapon_name.clone()
                } else {
                    format!("{} #{}", group.weapon_name, row.index + 1)
                };
                let head = |ui: &mut egui::Ui| {
                    let setup = a.profile.map(|p| p.title()).unwrap_or_else(|| "Unknown setup".into());
                    let summary = r
                        .stats
                        .iter()
                        .map(|s| advisor::display(s, 1.))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.weak(riven_mod_category_label(group.mod_category));
                    summary_and_right(ui, &format!("{setup} · {summary}"), |ui| {
                        if a.protected {
                            ui.strong("Protected");
                        } else {
                            ui.strong(a.action.label());
                        }
                        if let Some((b, v)) = a.alternate {
                            ui.label(format!("{} {v}", b.label()));
                        }
                        if let Some(t) = &a.tier {
                            ui.label(format!("Tier {t}"));
                        }
                        if let Some(v) = a.priority {
                            ui.label(format!("Kuva {v}"));
                        }
                        ui.label(format!(
                            "Roll {} · Potential {}",
                            advisor::grade(a.roll),
                            advisor::grade(a.profile.map(|p| p.potential()))
                        ));
                        ui.label(row.headline());
                    });
                };
                if list_row(
                    ui,
                    ("riven", &group.weapon_unique_name, row.index),
                    only_one,
                    &title,
                    head,
                    |ui| {
                        ui.push_id((&group.weapon_unique_name, row.index), |ui| {
                            changed |= row.details(ui, icons, &mut self.config.riven_advisor);
                            comparison(ui, &row, &self.config.riven_advisor, &inventory, sold.as_deref());
                        });
                    },
                ) {
                    on_screen.insert(group.weapon_unique_name.as_str());
                }
            }
        });
        if changed {
            self.save_config_only();
        }
        let visible = groups
            .iter()
            .filter(|g| on_screen.contains(g.weapon_unique_name.as_str()));
        self.ensure_riven_verdicts(ui.ctx(), riven_verdict_targets(visible, &slugs));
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
        let groups = vec![
            test_group("known_unique", "Known"),
            test_group("unknown_unique", "Unknown"),
        ];
        let slugs = HashMap::from([("known_unique".to_string(), "known_slug".to_string())]);
        let targets = riven_verdict_targets(&groups, &slugs);
        assert_eq!(targets, vec![("known_unique".to_string(), "known_slug".to_string())]);
    }

    #[test]
    fn sale_sort_and_search_are_per_copy() {
        let mut g = test_group("acrid", "Acrid");
        let mut second = g.rivens[0].clone();
        second.rerolls = 2;
        second.stats.push(wf_relic::DecodedStat {
            tag: "WeaponFireIterationsMod".into(),
            value: 20.,
            is_non_percentage: false,
            is_multiplier: false,
            deviation: None,
            is_positive: true,
        });
        g.rivens.push(second);
        let bulk =
            wf_relic::RivenBulkStats::from_entries_for_test(vec![(g.mod_category, g.weapon_name.clone(), true, 80)]);
        let groups = [g];
        let mut view = RivensView {
            sort: RivenSort::Price,
            ..Default::default()
        };
        let inventory = advisor::Inventory::local();
        let prefs = RivenSettings::default();
        let rows = view.rows(&groups, &inventory, &prefs, Some(&bulk), |_| {
            (Lazy::Loading, false, false)
        });
        assert_eq!(rows[0].index, 1);
        assert_eq!(rows[0].price(), Some(80));
        assert_eq!(rows[1].price(), None);
        view.search = "multishot".into();
        assert_eq!(
            view.rows(&groups, &inventory, &prefs, None, |_| (Lazy::Loading, false, false))
                .len(),
            1
        );
    }

    #[test]
    fn expanded_comparison_and_history_render_offline() {
        let mut group = test_group("catchmoon", "Catchmoon");
        group.rivens[0].stats = vec!["WeaponCritDamageMod", "WeaponFireIterationsMod"]
            .into_iter()
            .map(|tag| wf_relic::DecodedStat {
                tag: tag.into(),
                value: 10.,
                is_multiplier: false,
                deviation: None,
                is_non_percentage: false,
                is_positive: true,
            })
            .collect();
        group.rivens.push(group.rivens[0].clone());
        group.rivens[1].rank = 8;
        let groups = [group];
        let inventory = advisor::Inventory::local();
        let mut prefs = RivenSettings::default();
        let view = RivensView::default();
        let listing = RivenListings {
            median: Some(80),
            floor: Some(25),
            ceiling: Some(100),
            sample: 10,
            rolls: vec![],
            history: vec![(86400, 50), (172800, 80)],
            ceiling_low_confidence: false,
        };
        let rows = view.rows(&groups, &inventory, &prefs, None, |_| {
            (Lazy::Ready(Some(Arc::new(listing.clone()))), true, true)
        });
        assert_eq!(rows.len(), 2);
        let ctx = egui::Context::default();
        let icons = PolarityIcons::load(&ctx);
        for _ in 0..2 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.ctx().memory_mut(|m| m.set_everything_is_visible(true));
                rows[0].details(ui, &icons, &mut prefs);
                comparison(ui, &rows[0], &prefs, &inventory, None);
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn planner_skips_expensive_cycles_without_overspending() {
        let mut g = test_group("strun", "Strun");
        g.rivens[0].stats = ["WeaponZoomFovMod", "WeaponAmmoMaxMod"]
            .into_iter()
            .map(|tag| wf_relic::DecodedStat {
                tag: tag.into(),
                value: 3.,
                is_multiplier: false,
                is_non_percentage: false,
                is_positive: true,
                deviation: Some(0.),
            })
            .collect();
        g.rivens.push(g.rivens[0].clone());
        g.rivens[0].rerolls = 10;
        let groups = [g];
        let inv = advisor::Inventory {
            catalogue: wf_relic::RivenCatalogue::empty(),
            weapons: Default::default(),
        };
        let view = RivensView::default();
        let rows = view.rows(&groups, &inv, &RivenSettings::default(), None, |_| {
            (Lazy::Loading, false, false)
        });
        assert_eq!(plan(&rows, 4400, false), vec![(1, 900), (0, 3500)]);
        assert_eq!(plan(&rows, 4400, true), vec![(1, 1800)]);
        assert!(plan(&rows, 899, false).is_empty());
    }
}

//! The Relic Plan tab: which owned relics still help build an unmastered Prime.

use crate::*;

/// How many relic badges the Relics & Plan tab's "relics you own that can
/// still drop it" cell shows before collapsing the rest into a "+N more"
/// label (mirroring [`worst_off_part_cell`]'s "+N more" pattern). A part
/// with many owned sourcing relics would otherwise force that column — and,
/// via `egui::Grid`'s shared column widths, every row in the whole table —
/// wide enough to overflow the window horizontally. `g.relics` is already
/// sorted cheapest-first (see [`wf_relic::PrimePartGroup::relics`]), so the
/// shown relics are also the most actionable ones.
pub(crate) const RELIC_LIST_MAX_VISIBLE: usize = 3;

/// The Relics & Plan tab's per-frame snapshot from [`Loaded`], bundled
/// (mirroring [`RelicEvContext`]) so its `loaded_or_placeholder` call doesn't
/// grow into an unreadable tuple now that this tab's lazy pricing (see
/// ADR-0012) pulls in more fields than the original
/// `plans`/`owned_age_range`/`ages`/`active_tiers`.
pub(crate) struct RelicsTabData {
    pub(crate) plans: Option<Vec<PrimePlan>>,
    pub(crate) owned_age_range: Option<(Duration, Duration)>,
    pub(crate) ages: HashMap<String, Duration>,
    pub(crate) active_tiers: HashSet<String>,
    pub(crate) priceable_relic_slugs: Vec<String>,
    pub(crate) unmastered_primes: Vec<String>,
    pub(crate) index: Arc<RelicIndex>,
    pub(crate) item_index: Arc<ItemIndex>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RelicsSort {
    MostOwned,
    ActionableNow,
    Alphabetical,
}

/// Whether any relic sourcing `plan` currently has an active Fissure.
pub(crate) fn plan_is_live(plan: &PrimePlan, active_tiers: &HashSet<String>) -> bool {
    plan.parts
        .iter()
        .flat_map(|g| &g.relics)
        .any(|r| active_tiers.contains(wf_relic::tier_of(&r.relic_display)))
}

/// The tab's controls.
pub(crate) struct PlanView {
    search: String,
    sort: RelicsSort,
}

impl Default for PlanView {
    fn default() -> Self {
        Self { search: String::new(), sort: RelicsSort::MostOwned }
    }
}

impl PlanView {
    fn controls(&mut self, ui: &mut egui::Ui) {
        search_ui(ui, &mut self.search);
        ui.horizontal(|ui| {
            ui.label("Sort:");
            ui.selectable_value(&mut self.sort, RelicsSort::MostOwned, "Most owned");
            ui.selectable_value(&mut self.sort, RelicsSort::ActionableNow, "Actionable now");
            ui.selectable_value(&mut self.sort, RelicsSort::Alphabetical, "Alphabetical");
        });
    }

    /// The Primes to list: those whose name, a part, or a relic matches the
    /// search. `plans` arrive ranked by most owned.
    fn rows(&self, mut plans: Vec<PrimePlan>, active_tiers: &HashSet<String>) -> Vec<PrimePlan> {
        let search = Search::new(&self.search);
        plans.retain(|p| {
            search.matches(&p.prime)
                || p.parts.iter().any(|g| {
                    search.matches(&g.part.part) || g.relics.iter().any(|r| search.matches(&r.relic_display))
                })
        });
        match self.sort {
            RelicsSort::MostOwned => {}
            RelicsSort::ActionableNow => plans.sort_by(|a, b| {
                plan_is_live(b, active_tiers)
                    .cmp(&plan_is_live(a, active_tiers))
                    .then(b.total_owned.cmp(&a.total_owned))
                    .then_with(|| a.prime.cmp(&b.prime))
            }),
            RelicsSort::Alphabetical => plans.sort_by(|a, b| a.prime.cmp(&b.prime)),
        }
        plans
    }
}

impl BrowseApp {
    pub(crate) fn relics_tab(&mut self, ui: &mut egui::Ui) {
        // Clone the pieces this frame needs and drop the lock immediately,
        // rather than holding it across the whole render below — the only
        // other lock-holder is the background poller's brief write.
        let Some(RelicsTabData {
            plans,
            owned_age_range,
            ages,
            active_tiers,
            priceable_relic_slugs,
            unmastered_primes,
            index,
            item_index,
        }) = self.loaded_or_placeholder(ui, |l| RelicsTabData {
            plans: l.live.plans.clone(),
            owned_age_range: l.live.owned_age_range,
            ages: l.live.ages.clone(),
            active_tiers: l.live.active_tiers.clone(),
            priceable_relic_slugs: l.live.priceable_relic_slugs.clone(),
            unmastered_primes: l.live.unmastered_primes.clone(),
            index: l.index.clone(),
            item_index: l.item_index.clone(),
        })
        else {
            return;
        };
        // Fire (or retry) this tab's lazy Set/relic price fetches every frame
        // it renders (see ADR-0012) — cheap: `ensure_lazy_prices` only spawns
        // a fetch for a key that's not already `Loading` or still on cooldown.
        self.ensure_lazy_prices(
            priceable_relic_slugs.iter().map(|s| (s.clone(), s.clone())).collect(),
            &self.relics_plan_relic_prices,
        );
        self.ensure_lazy_prices(
            set_price_targets(&unmastered_primes, &item_index),
            &self.relics_plan_set_prices,
        );
        let Some(plans) = plans else {
            ui.label(NO_OWNED_DATA_MSG);
            return;
        };

        self.relic_plan.controls(ui);
        ui.add_space(4.0);

        owned_age_label(ui, owned_age_range);

        if plans.is_empty() {
            ui.label("no unmastered primes found among your scanned relics");
            return;
        }

        let plans = self.relic_plan.rows(plans, &active_tiers);
        if show_if_filtered_empty(ui, &plans) {
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for p in &plans {
                ui.horizontal(|ui| {
                    ui.strong(&p.prime);
                    ui.weak(format!("owned {}", p.total_owned));
                    ui.weak(format!(
                        "Set: {}",
                        lazy_price_str(self.relics_plan_set_prices.get(&p.prime))
                    ));
                });
                egui::Grid::new(format!("relics_plan_grid_{}", p.prime))
                    .num_columns(4)
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("part");
                        ui.strong("owned");
                        ui.strong("need");
                        ui.strong("relics you own that can still drop it");
                        ui.end_row();

                        for g in &p.parts {
                            ui.label(&g.part.part);
                            ui.label(owned_count_cell(g.owned));
                            ui.label(need_count_cell(g.build_quantity));
                            ui.horizontal_wrapped(|ui| {
                                if g.relics.is_empty() {
                                    ui.weak("none of your relics drop this (see Buy or Farm)");
                                }
                                for (i, r) in g.relics.iter().take(RELIC_LIST_MAX_VISIBLE).enumerate() {
                                    if i > 0 {
                                        ui.label(",");
                                    }
                                    rarity_pip(ui, &r.rarity);
                                    let is_live =
                                        active_tiers.contains(wf_relic::tier_of(&r.relic_display));
                                    let flag = if is_live { "*" } else { "" };
                                    let stale = stale_marker(&ages, &r.relic_display);
                                    let price = relic_slug(&index, &r.relic_display)
                                        .map(|slug| {
                                            format!(
                                                " ({})",
                                                lazy_price_str(self.relics_plan_relic_prices.get(&slug))
                                            )
                                        })
                                        .unwrap_or_default();
                                    let qty = match r.evidence {
                                        wf_relic::RelicEvidence::Confirmed(n) => format!("x{n}"),
                                        wf_relic::RelicEvidence::SeenOnly => "seen".to_string(),
                                    };
                                    ui.label(format!("{}{flag} {qty}{price}{stale}", r.relic_display));
                                }
                                let hidden = g.relics.len().saturating_sub(RELIC_LIST_MAX_VISIBLE);
                                if hidden > 0 {
                                    ui.weak(format!("(+{hidden} more)"));
                                }
                            });
                            ui.end_row();
                        }
                    });
                ui.add_space(6.0);
            }
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "* = a fissure of that relic's tier is active right now   ⚠ = count not \
                 re-confirmed recently, may be stale",
            )
            .small()
            .weak(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(prime: &str, total_owned: u32, relic: &str) -> PrimePlan {
        PrimePlan {
            prime: prime.to_string(),
            parts: vec![wf_relic::PrimePartGroup {
                part: PrimePart { prime: prime.to_string(), part: "Systems".to_string() },
                build_quantity: Some(1),
                owned: None,
                relics: vec![wf_relic::PrimeRelicSource {
                    relic_display: relic.to_string(),
                    evidence: wf_relic::RelicEvidence::SeenOnly,
                    rarity: "Rare".to_string(),
                    plat: None,
                }],
            }],
            total_owned,
            set_plat: None,
        }
    }

    fn listed(view: PlanView) -> Vec<String> {
        let plans = vec![plan("Volt Prime", 9, "Axi V1"), plan("Ash Prime", 4, "Lith A1"), plan("Bo Prime", 1, "Lith B1")];
        let active = HashSet::from(["Lith".to_string()]);
        view.rows(plans, &active).into_iter().map(|p| p.prime).collect()
    }

    #[test]
    fn actionable_now_puts_primes_with_an_active_fissure_first() {
        let view = PlanView { sort: RelicsSort::ActionableNow, ..Default::default() };
        assert_eq!(listed(view), ["Ash Prime", "Bo Prime", "Volt Prime"]);
        assert_eq!(listed(PlanView::default()), ["Volt Prime", "Ash Prime", "Bo Prime"]);
    }

    #[test]
    fn search_reaches_primes_parts_and_relics() {
        let search = |text: &str| listed(PlanView { search: text.to_string(), ..Default::default() });
        assert_eq!(search("volt"), ["Volt Prime"]);
        assert_eq!(search("LITH"), ["Ash Prime", "Bo Prime"]);
        assert_eq!(search("systems").len(), 3);
        assert!(search("nothing").is_empty());
    }
}

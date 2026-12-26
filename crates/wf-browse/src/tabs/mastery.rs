//! The Mastery tab: every Prime, its parts, and the wishlist.

use crate::*;

/// Insert or remove a wishlist `key` (see [`wf_relic::wishlist::key`]) from
/// `set` per `wishlisted` — the pure mutation [`BrowseApp::set_wishlisted`]'s
/// checkbox handler applies before persisting.
pub(crate) fn toggle_membership(set: &mut HashSet<String>, key: &str, wishlisted: bool) {
    if wishlisted {
        set.insert(key.to_string());
    } else {
        set.remove(key);
    }
}

/// The Mastery tab's per-row read-only lookups, bundled (mirroring
/// [`RelicEvContext`]) so [`BrowseApp::mastery_prime_row`] doesn't carry them
/// as separate parameters (clippy's `too_many_arguments`).
#[derive(Clone, Copy)]
pub(crate) struct MasteryRowContext<'a> {
    pub(crate) quantities: &'a PartQuantities,
    pub(crate) part_market: &'a HashMap<PrimePart, PartMarketInfo>,
    pub(crate) owned_parts: &'a OwnedParts,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MasteryFilter {
    All,
    MasteredOnly,
    UnmasteredOnly,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MasterySort {
    Alphabetical,
    UnmasteredFirst,
}

/// The tab's controls.
pub(crate) struct MasteryView {
    search: String,
    show: MasteryFilter,
    sort: MasterySort,
}

impl Default for MasteryView {
    fn default() -> Self {
        Self { search: String::new(), show: MasteryFilter::All, sort: MasterySort::Alphabetical }
    }
}

impl MasteryView {
    fn controls(&mut self, ui: &mut egui::Ui) {
        search_ui(ui, &mut self.search);
        ui.horizontal(|ui| {
            ui.label("Show:");
            ui.selectable_value(&mut self.show, MasteryFilter::All, "All");
            ui.selectable_value(&mut self.show, MasteryFilter::MasteredOnly, "Mastered");
            ui.selectable_value(&mut self.show, MasteryFilter::UnmasteredOnly, "Unmastered");
            ui.add_space(12.0);
            ui.label("Sort:");
            ui.selectable_value(&mut self.sort, MasterySort::Alphabetical, "Alphabetical");
            ui.selectable_value(&mut self.sort, MasterySort::UnmasteredFirst, "Unmastered first");
        });
    }

    /// The Primes to list under each category, in the fixed category order;
    /// categories left empty are dropped. A search matches a Prime's name or
    /// any of its parts. Sorting applies within a category. `entries` arrive
    /// alphabetical.
    fn rows(
        &self,
        entries: Vec<MasteryEntry>,
        quantities: &PartQuantities,
    ) -> Vec<(EquipmentCategory, Vec<MasteryEntry>)> {
        let search = Search::new(&self.search);
        let mut by_category: HashMap<EquipmentCategory, Vec<MasteryEntry>> = HashMap::new();
        for entry in entries {
            let shown = match self.show {
                MasteryFilter::All => true,
                MasteryFilter::MasteredOnly => entry.mastered == Some(true),
                MasteryFilter::UnmasteredOnly => entry.mastered == Some(false),
            };
            if shown
                && (search.matches(&entry.prime)
                    || quantities.parts_for(&entry.prime).iter().any(|(part, _)| search.matches(part)))
            {
                by_category.entry(quantities.category_for(&entry.prime)).or_default().push(entry);
            }
        }
        CATEGORY_ORDER
            .into_iter()
            .filter_map(|category| {
                let mut entries = by_category.remove(&category)?;
                if self.sort == MasterySort::UnmasteredFirst {
                    entries.sort_by_key(|e| e.mastered);
                }
                Some((category, entries))
            })
            .collect()
    }
}

/// "3 / 10" of these Primes are mastered, or "? / 10" when that's unknown.
pub(crate) fn mastered_of<'a>(entries: impl Iterator<Item = &'a MasteryEntry>) -> String {
    let status: Vec<Option<bool>> = entries.map(|e| e.mastered).collect();
    let mastered = match status.iter().copied().collect::<Option<Vec<bool>>>() {
        Some(known) => known.into_iter().filter(|m| *m).count().to_string(),
        None => "?".to_string(),
    };
    format!("{mastered} / {}", status.len())
}

impl BrowseApp {
    /// Mark/unmark `key` and persist the wishlist immediately — best-effort,
    /// matching every other save in this app.
    pub(crate) fn set_wishlisted(&mut self, key: &str, wishlisted: bool) {
        toggle_membership(&mut self.wishlist, key, wishlisted);
        let _ = wf_relic::wishlist::save(&self.wishlist);
    }

    /// The Mastery tab: a 3-level tree — category (fixed WFinfo order) →
    /// Prime → part — matching WFinfo's Equipment window. Both levels are
    /// collapsed by default ([`egui::CollapsingHeader`], no expand/collapse
    /// interaction existed anywhere in `wf-browse` before this); the
    /// Show/Sort controls apply *within* each category, not across them, so
    /// the category order itself never moves.
    pub(crate) fn mastery_tab(&mut self, ui: &mut egui::Ui) {
        let Some((mastery_rows, quantities, part_market, owned_parts)) =
            self.loaded_or_placeholder(ui, |l| {
                (
                    l.mastery_rows.clone(),
                    l.quantities.clone(),
                    l.part_market.clone(),
                    l.live.owned_parts.clone(),
                )
            })
        else {
            return;
        };

        self.mastery.controls(ui);
        ui.add_space(6.0);

        let categories = self.mastery.rows(mastery_rows, &quantities);
        let listed = || categories.iter().flat_map(|(_, entries)| entries);
        ui.label(format!("{} mastered", mastered_of(listed())));
        ui.add_space(4.0);

        let force_open = Search::new(&self.mastery.search).force_open();
        let row_ctx = MasteryRowContext {
            quantities: &quantities,
            part_market: &part_market,
            owned_parts: &owned_parts,
        };

        egui::ScrollArea::vertical().show(ui, |ui| {
            for (category, entries) in &categories {
                egui::CollapsingHeader::new(format!("{}  ({})", category.label(), mastered_of(entries.iter())))
                .id_salt(("mastery_category", category.label()))
                .default_open(false)
                .open(force_open)
                .show(ui, |ui| {
                    for entry in entries {
                        self.mastery_prime_row(ui, entry, &row_ctx, force_open);
                    }
                });
            }
        });
    }

    /// One Prime's row in the Mastery tab's tree: a collapsed-by-default
    /// header carrying today's mastered/unmastered dim-or-checkmark
    /// treatment, expanding to a part-level table with the owned/need cell
    /// (reused from the Relics & Plan tab), a vaulted badge and ducat value
    /// (both already fetched via the item catalogue, never shown in
    /// `wf-browse` before this), and the existing per-part wishlist checkbox.
    pub(crate) fn mastery_prime_row(
        &mut self,
        ui: &mut egui::Ui,
        entry: &MasteryEntry,
        ctx: &MasteryRowContext,
        force_open: Option<bool>,
    ) {
        let MasteryRowContext { quantities, part_market, owned_parts } = *ctx;
        let (status_text, status_color) = match entry.mastered {
            Some(true) => ("✓ mastered", MASTERED_COLOR),
            Some(false) => ("— unmastered", UNMASTERED_COLOR),
            None => ("? unknown", UNMASTERED_COLOR),
        };
        let header = egui::RichText::new(format!("{}  {status_text}", entry.prime)).color(status_color);

        let mut parts = quantities.parts_for(&entry.prime);
        parts.sort();

        egui::CollapsingHeader::new(header)
            .id_salt(("mastery_prime", &entry.prime))
            .default_open(false)
            .open(force_open)
            .show(ui, |ui| {
                egui::Grid::new(format!("mastery_parts_grid_{}", entry.prime))
                    .num_columns(6)
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("part");
                        ui.strong("owned");
                        ui.strong("need");
                        ui.strong("vaulted");
                        ui.strong("ducats");
                        ui.strong("wishlist");
                        ui.end_row();

                        for (part, quantity) in &parts {
                            let pp = PrimePart { prime: entry.prime.clone(), part: part.clone() };
                            ui.label(part);

                            ui.label(owned_count_cell(owned_parts.count(&pp)));
                            ui.label(need_count_cell(Some(*quantity)));

                            let info = part_market.get(&pp);
                            if info.is_some_and(|i| i.vaulted) {
                                ui.colored_label(STALE_COLOR, "vaulted");
                            } else {
                                ui.label("");
                            }
                            ui.label(
                                info.and_then(|i| i.ducats)
                                    .map(|d| format!("{d}d"))
                                    .unwrap_or_else(|| "—".to_string()),
                            );

                            let key = wf_relic::wishlist::key(&pp);
                            let mut checked = self.wishlist.contains(&key);
                            if ui.checkbox(&mut checked, "").changed() {
                                self.set_wishlisted(&key, checked);
                            }
                            ui.end_row();
                        }
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primes_are_grouped_filtered_and_sorted_within_their_category() {
        let part = |prime: &str, part: &str, category| (prime.to_string(), part.to_string(), 1, category);
        let quantities = PartQuantities::from_entries_with_category_for_test(vec![
            part("Bo Prime", "Handle", EquipmentCategory::Melee),
            part("Ash Prime", "Systems", EquipmentCategory::Warframe),
            part("Volt Prime", "Systems", EquipmentCategory::Warframe),
        ]);
        let listed = |view: MasteryView| -> Vec<(EquipmentCategory, Vec<String>)> {
            let entries = [("Ash Prime", true), ("Bo Prime", true), ("Volt Prime", false)]
                .map(|(prime, mastered)| MasteryEntry { prime: prime.to_string(), mastered: Some(mastered) });
            let rows = view.rows(entries.to_vec(), &quantities);
            rows.into_iter().map(|(c, e)| (c, e.into_iter().map(|e| e.prime).collect())).collect()
        };
        let (warframe, melee) = (EquipmentCategory::Warframe, EquipmentCategory::Melee);
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();

        let sorted = MasteryView { sort: MasterySort::UnmasteredFirst, ..Default::default() };
        assert_eq!(listed(sorted), [(warframe, names(&["Volt Prime", "Ash Prime"])), (melee, names(&["Bo Prime"]))]);
        let mastered = MasteryView { show: MasteryFilter::MasteredOnly, ..Default::default() };
        assert_eq!(listed(mastered), [(warframe, names(&["Ash Prime"])), (melee, names(&["Bo Prime"]))]);
        let by_part = MasteryView { search: "handle".to_string(), ..Default::default() };
        assert_eq!(listed(by_part), [(melee, names(&["Bo Prime"]))]);
    }

    #[test]
    fn toggle_membership_marks_and_unmarks() {
        let mut set: HashSet<String> = HashSet::new();
        toggle_membership(&mut set, "Ember Prime Systems", true);
        assert!(set.contains("Ember Prime Systems"));
        toggle_membership(&mut set, "Ember Prime Systems", false);
        assert!(!set.contains("Ember Prime Systems"));
        // Unmarking something never marked is a no-op, not an error.
        toggle_membership(&mut set, "Volt Prime Chassis", false);
        assert!(set.is_empty());
    }

    #[test]
    fn set_wishlisted_round_trips_through_wf_cache_disk() {
        // Point XDG_CACHE_HOME at a throwaway temp dir for this test only, so
        // `wf_data::cache::cache_dir()` never touches the real
        // `~/.cache/warframe-lite/wishlist.json` a running `wf-browse` (or
        // this very test suite, run again later) might depend on.
        let dir = std::env::temp_dir().join(format!("wf-browse-wishlist-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("XDG_CACHE_HOME", &dir);

        // A throwaway runtime just to obtain a `Handle` — this test never
        // actually spawns anything onto it.
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut app = BrowseApp::new(
            Arc::new(Mutex::new(None)),
            wf_relic::Wishlist::new(),
            rt.handle().clone(),
            wf_data::http_client(),
            "pc".to_string(),
            LazyPrices::default(),
            LazyPrices::default(),
            wf_data::riven_market::RivenMarketClient::new(wf_data::http_client(), "pc"),
            Config::default(),
            PathBuf::from("config.toml"),
            tokio::sync::watch::channel(None).0,
            Arc::new(tokio::sync::Notify::new()),
            startup_progress(),
            Arc::new(Mutex::new(None)),
        );
        app.set_wishlisted("Ember Prime Systems", true);
        let on_disk = wf_relic::wishlist::load();
        assert!(on_disk.contains("Ember Prime Systems"));

        app.set_wishlisted("Ember Prime Systems", false);
        let on_disk = wf_relic::wishlist::load();
        assert!(!on_disk.contains("Ember Prime Systems"));

        std::env::remove_var("XDG_CACHE_HOME");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

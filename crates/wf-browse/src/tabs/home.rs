//! The Home tab: settings, Scan Memory, and what was loaded from where.

use crate::*;

/// Standard Warframe mission types, offered by the fissure-filter's
/// mission-type checkboxes. The live API's `mission_type` field is
/// free-form text, so this is a curated (not authoritative) list — the
/// values here must match the API's own spelling exactly, since
/// `FissureFilter::matches` compares by plain string equality. `warframestat.us`
/// sends `"Extermination"` (confirmed against the live API, 2026-08-14), not
/// the in-game menu's "Exterminate" — using the latter here silently
/// excluded every Exterminate fissure from the panel, filter checked or not.
pub(crate) const MISSION_TYPES: [&str; 13] = [
    "Assassination",
    "Capture",
    "Defense",
    "Disruption",
    "Excavation",
    "Extermination",
    "Hijack",
    "Interception",
    "Mobile Defense",
    "Rescue",
    "Sabotage",
    "Spy",
    "Survival",
];

/// Mission-type checkboxes for the fissure filter, wrapped across lines since
/// [`MISSION_TYPES`] is too long for one row at this panel's width.
pub(crate) fn mission_type_filter_ui(ui: &mut egui::Ui, selected: &mut HashSet<String>) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Mission:");
        for mission_type in MISSION_TYPES {
            let mut checked = selected.contains(mission_type);
            if ui.checkbox(&mut checked, mission_type).changed() {
                if checked {
                    selected.insert(mission_type.to_string());
                } else {
                    selected.remove(mission_type);
                }
            }
        }
    });
}

/// Kind checkboxes (Normal / Steel Path / Void Storm) for the fissure
/// filter. Stored as the no-space tokens `FissureFilter::kinds` expects
/// ("Normal"/"SteelPath"/"VoidStorm"), labeled with their display names.
pub(crate) fn fissure_kind_filter_ui(ui: &mut egui::Ui, selected: &mut HashSet<String>) {
    const KINDS: [(&str, &str); 3] =
        [("Normal", "Normal"), ("SteelPath", "Steel Path"), ("VoidStorm", "Void Storm")];
    ui.horizontal(|ui| {
        ui.label("Kind:");
        for (token, label) in KINDS {
            let mut checked = selected.contains(token);
            if ui.checkbox(&mut checked, label).changed() {
                if checked {
                    selected.insert(token.to_string());
                } else {
                    selected.remove(token);
                }
            }
        }
    });
}

/// The Home tab's own sub-nav: general app settings/actions, the
/// drag-to-place overlay mock, and the fissure filter. Split out so
/// Placement's mock screen (260px tall on its own) doesn't force Overview's
/// shorter content to scroll past it too, and so Placement's fields (which
/// already live-apply and save themselves on release) don't need to share a
/// page with the one field that still needs an explicit Save (the account id
/// text box). Fissures gets its own page rather than sharing Placement's
/// since the filter's three checkbox rows are a distinct, growing concern
/// (mission types alone are 13 checkboxes) with nothing placement-related
/// about it beyond both living under [`OverlayConfig`].
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum HomeSubTab {
    Overview,
    Placement,
    Fissures,
}

/// The latest Scan Memory run's step list, shared between the UI (which
/// starts a run and renders it) and [`poll`] (which runs its last step).
pub(crate) type SharedScanProgress = Arc<Mutex<Option<Progress>>>;

/// Best-effort: open KDE's global-shortcuts settings module.
pub(crate) fn open_kde_shortcuts(status: &mut String) {
    for (cmd, args) in [
        ("systemsettings", &["kcm_keys"][..]),
        ("kcmshell6", &["kcm_keys"][..]),
        ("kcmshell5", &["kcm_keys"][..]),
    ] {
        if std::process::Command::new(cmd).args(args).spawn().is_ok() {
            *status = "Opened KDE shortcut settings".to_string();
            return;
        }
    }
    *status = "Couldn't open KDE settings — add a custom shortcut manually".to_string();
}

/// Scan Memory's steps, in order — indices into [`scan_progress_steps`]'s
/// step list (see [`run_memory_scan`]; the last one is run by [`poll`]).
pub(crate) mod scan_step {
    pub const FIND_GAME: usize = 0;
    pub const READ_TOKEN: usize = 1;
    pub const DOWNLOAD: usize = 2;
    pub const RIVENS: usize = 3;
    pub const RELICS: usize = 4;
    pub const PARTS: usize = 5;
    pub const REFRESH: usize = 6;

    /// The step that decodes and saves `section`.
    pub fn of(section: wf_mem::Section) -> usize {
        match section {
            wf_mem::Section::Rivens => RIVENS,
            wf_mem::Section::Relics => RELICS,
            wf_mem::Section::Parts => PARTS,
        }
    }
}

/// A fresh step list for one Scan Memory run.
pub(crate) fn scan_progress_steps() -> Progress {
    Progress::new(
        "Memory scan",
        &[
            ("Find the running game", "local — process list"),
            ("Read session token", "local — the game's memory, read-only; never written"),
            ("Download your inventory", "DE's inventory API (api.warframe.com, else mobile.warframe.com)"),
            ("Decode & save rivens", "riven catalogue: local cache, else WFCD on raw.githubusercontent.com"),
            ("Decode & save owned relics", "relic names: local cache, else WFCD on raw.githubusercontent.com"),
            ("Decode & save Prime Parts", "part quantities: local cache, else WFCD on raw.githubusercontent.com"),
            ("Refresh tabs", "re-read local files + fissures from api.warframestat.us"),
        ],
    )
}

/// Move `progress` along as `wf_mem` reports each [`wf_mem::ScanStage`].
pub(crate) fn apply_scan_stage(progress: &Progress, stage: wf_mem::ScanStage) {
    use scan_step as sc;
    match stage {
        wf_mem::ScanStage::FindingGame => progress.start(sc::FIND_GAME),
        wf_mem::ScanStage::ReadingMemory { pid } => {
            progress.done(sc::FIND_GAME, format!("found process {pid}"));
            progress.start(sc::READ_TOKEN);
            progress.detail(sc::READ_TOKEN, format!("process {pid}"));
        }
        wf_mem::ScanStage::Downloading { host } => {
            let snap = progress.snapshot();
            if snap.steps[sc::READ_TOKEN].state.is_running() {
                progress.done(sc::READ_TOKEN, "token found");
            }
            if snap.steps[sc::DOWNLOAD].state.is_running() {
                // A second host: the first returned nothing usable.
                progress.detail(sc::DOWNLOAD, format!("first host failed — trying {host}"));
            } else {
                progress.start(sc::DOWNLOAD);
                progress.detail(sc::DOWNLOAD, format!("requesting from {host}"));
            }
        }
    }
}

/// Run one Scan Memory (#72) the same way `wf-lite mem-scan` does —
/// `wf_mem::scan_and_fetch` → `wf_mem::save_inventory` — reporting
/// every stage to `progress`. Returns a one-line summary, or the first
/// error (every `wf_mem` error is passed through verbatim, e.g. the exact
/// `sudo setcap` hint). On error the failing step is marked and the run
/// finished; on success the last step ("Refresh tabs") is left for [`poll`].
pub(crate) async fn run_memory_scan(
    client: &reqwest::Client,
    saved_account: Option<&str>,
    progress: &Progress,
) -> Result<String, String> {
    let result = run_memory_scan_steps(client, saved_account, progress).await;
    if let Err(e) = &result {
        progress.fail_current(e.clone());
        progress.finish();
    }
    result
}

pub(crate) async fn run_memory_scan_steps(
    client: &reqwest::Client,
    saved_account: Option<&str>,
    progress: &Progress,
) -> Result<String, String> {
    let raw = wf_mem::scan_and_fetch_reporting(client, saved_account, &|stage| apply_scan_stage(progress, stage))
        .await
        .map_err(|e| format!("{e:#}"))?;
    progress.done(scan_step::DOWNLOAD, format!("{} KB received", raw.len().div_ceil(1024)));

    // One section failing is shown on its own step rather than failing the
    // run: the others were still saved and the tabs should pick them up.
    let reports = wf_mem::save_inventory(
        client,
        &raw,
        &OwnedInventory::open(),
        &|section| progress.start(scan_step::of(section)),
        &|report| end_section_step(progress, report),
    )
    .await;
    Ok(reports.iter().map(wf_mem::SectionReport::line).collect::<Vec<_>>().join("; "))
}

/// End one decode-and-save step: what was written, and where the names came
/// from.
pub(crate) fn end_section_step(progress: &Progress, report: &wf_mem::SectionReport) {
    let step = scan_step::of(report.section);
    let origin = report.catalogue.as_ref();
    let mut detail = report.line();
    if let Some(origin) = origin {
        detail.push_str(&format!("; catalogue {}", origin.describe()));
    }
    match &report.outcome {
        Err(_) => progress.fail(step, detail),
        Ok(saved) if saved.kept > 0 || matches!(origin, Some(wf_cache::Origin::StaleCache { .. })) => {
            progress.warn(step, detail)
        }
        Ok(_) => progress.done(step, detail),
    }
}

/// "Startup data load — finished 3m ago, took 8.2s" / "… — running".
pub(crate) fn log_heading(log: &StepLog) -> String {
    match (log.total(), log.finished_ago()) {
        (Some(took), Some(ago)) => format!(
            "{} — finished {}, took {}",
            log.title,
            wf_cache::format_age(ago),
            progress::format_took(took)
        ),
        _ => format!("{} — running", log.title),
    }
}

/// Widest the source column of [`progress_grid`] gets.
const SOURCE_WIDTH: f32 = 240.0;

/// Render a [`StepLog`] as a 4-column grid: status, step, source (where the
/// data can come from) and what actually happened / how long it took. The last
/// two wrap: a source is often a sentence, and an error several.
pub(crate) fn progress_grid(ui: &mut egui::Ui, log: &StepLog) {
    let ok = egui::Color32::from_rgb(110, 200, 130);
    let warn = ui.visuals().warn_fg_color;
    let err = ui.visuals().error_fg_color;
    let weak = ui.visuals().weak_text_color();
    let normal = ui.visuals().text_color();
    egui::Grid::new(format!("progress_{}", log.title)).num_columns(4).spacing([12.0, 4.0]).striped(true).show(
        ui,
        |ui| {
            for step in &log.steps {
                match &step.state {
                    StepState::Running { .. } => {
                        ui.add(egui::Spinner::new());
                    }
                    StepState::Pending => {
                        ui.weak("·");
                    }
                    StepState::Done { .. } => {
                        ui.colored_label(ok, "✔");
                    }
                    StepState::Warn { .. } => {
                        ui.colored_label(warn, "⚠");
                    }
                    StepState::Failed { .. } => {
                        ui.colored_label(err, "✖");
                    }
                    StepState::Skipped { .. } => {
                        ui.weak("–");
                    }
                }
                ui.label(&step.label);
                ui.vertical(|ui| {
                    ui.set_max_width(SOURCE_WIDTH);
                    ui.add(egui::Label::new(egui::RichText::new(&step.source).weak()).wrap());
                });
                let took = step.took.map(|t| format!("  ({})", progress::format_took(t))).unwrap_or_default();
                let (color, text) = match &step.state {
                    StepState::Pending => (weak, "waiting".to_string()),
                    StepState::Running { detail } => {
                        (normal, detail.clone().unwrap_or_else(|| "working…".to_string()))
                    }
                    StepState::Done { detail } => (normal, format!("{detail}{took}")),
                    StepState::Warn { detail } => (warn, format!("{detail}{took}")),
                    StepState::Failed { detail } => (err, format!("{detail}{took}")),
                    StepState::Skipped { detail } => (weak, detail.to_string()),
                };
                ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
                ui.end_row();
            }
        },
    );
}

impl BrowseApp {
    /// The Home tab (#72): the default tab on open, replacing the old
    /// Mastery default. Its own sub-nav (see [`HomeSubTab`]) — Overview (Scan
    /// Memory, account id, hotkey help, Save), Placement (the drag-to-place
    /// overlay mock), and Fissures (the fissure-panel filter) — replaces the
    /// single scroll-everything page the Settings section folded into at
    /// #77: that page's drag-to-place mock alone is 260px tall, easily
    /// pushing Overview's shorter content past the window's min height
    /// (760x560) even though the sections have nothing to do with each
    /// other.
    pub(crate) fn home_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Home");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.home_sub_tab, HomeSubTab::Overview, "Overview");
            ui.selectable_value(&mut self.home_sub_tab, HomeSubTab::Placement, "Placement");
            ui.selectable_value(&mut self.home_sub_tab, HomeSubTab::Fissures, "Fissures");
        });
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        egui::ScrollArea::vertical().id_salt("home_scroll").show(ui, |ui| match self.home_sub_tab {
            HomeSubTab::Overview => self.home_overview_tab(ui),
            HomeSubTab::Placement => self.home_placement_tab(ui),
            HomeSubTab::Fissures => self.home_fissures_tab(ui),
        });
    }

    /// The Home tab's Overview page (see [`HomeSubTab`]): account-id status,
    /// the Scan Memory action, Mastery account id (with "Detect"),
    /// hotkey-bind help, UI text size, and Save.
    ///
    /// A deliberate Scan Memory click is the map's required consent (see this
    /// module's docs and CONTEXT.md's Notes) — no confirmation dialog, and
    /// deliberately no preflight "is the game running" / "do we have the
    /// capability" check before it: the real scan's own error already
    /// surfaces the right guidance reactively once it lands, exactly like the
    /// CLI (`wf-lite mem-scan`).
    ///
    /// Save here only ever needed to persist the account id text field — every
    /// other field this app can save (placement/opacity/fissures on
    /// [`Self::home_placement_tab`], UI text size below) already commits
    /// itself on change, so a bare click with nothing else pending just
    /// re-saves the same account id and re-pushes the unchanged overlay
    /// settings (harmless, see [`Self::commit_overlay_settings`]).
    pub(crate) fn home_overview_tab(&mut self, ui: &mut egui::Ui) {
        if self.account_id.trim().is_empty() {
            ui.label("Mastery account id: not set — set it below");
        } else {
            ui.label(format!("Mastery account id: {}", self.account_id.trim()));
        }
        ui.add_space(14.0);
        ui.separator();
        ui.add_space(10.0);

        // A landed result clears the in-flight flag the first frame it's
        // observed; `spawn_scan` clears `scan_status` back to `None` the
        // moment it fires a new scan, so this never flashes a stale result
        // while a fresh scan is running.
        let current = self.scan_status.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if self.scanning && current.is_some() {
            self.scanning = false;
        }

        if ui.add_enabled(!self.scanning, egui::Button::new("Scan Memory")).clicked() {
            self.spawn_scan();
        }
        ui.add_space(6.0);

        let scan_log = self.scan_progress.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(Progress::snapshot);
        match &scan_log {
            Some(log) => {
                if let Some(Ok(summary)) = &current {
                    ui.label(format!("done: {summary}"));
                }
                progress_grid(ui, log);
            }
            None => {
                ui.label(
                    egui::RichText::new(format!(
                        "Reads your inventory from the running game: finds the game process and reads \
                         its session token from memory (local, read-only), then sends one request to \
                         DE's inventory API (api.warframe.com) and saves your owned relics, Prime Parts \
                         and rivens locally. Item names are looked up from WFCD on GitHub if not \
                         already cached. {}-minute cooldown between scans.",
                        wf_mem::SCAN_COOLDOWN.as_secs() / 60
                    ))
                    .weak(),
                );
                if let Some(age) = wf_mem::last_scan_age() {
                    ui.label(format!("Last scan: {}", wf_cache::format_age(age)));
                }
            }
        }

        ui.add_space(14.0);
        ui.separator();
        ui.label("Mastery account id");
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.account_id)
                    .hint_text("24-hex account id")
                    .desired_width(240.0),
            );
            if ui
                .button("Detect")
                .on_hover_text("From EE.log, falling back to the running game's memory")
                .clicked()
            {
                self.detect_account();
            }
        });

        ui.add_space(10.0);
        ui.separator();
        ui.label("Show/hide hotkey");
        ui.label(
            egui::RichText::new(
                "Wayland can't let the overlay grab a global key. Bind this command \
                 as a KDE custom shortcut:",
            )
            .weak(),
        );
        ui.horizontal(|ui| {
            ui.code("wf-lite toggle");
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text("wf-lite toggle".to_string());
                self.settings_status = "Copied command".to_string();
            }
            if ui.button("Open KDE shortcuts").clicked() {
                open_kde_shortcuts(&mut self.settings_status);
            }
        });

        ui.add_space(10.0);
        ui.separator();
        ui.label("UI text size");
        let r = ui.add(egui::Slider::new(&mut self.config.ui.font_scale, 0.8..=1.6).text("×"));
        if r.changed() {
            apply_font_scale(ui.ctx(), self.config.ui.font_scale);
        }
        if r.drag_stopped() || r.lost_focus() {
            self.save_config_only();
        }

        ui.add_space(14.0);
        if ui.button("Save").clicked() {
            self.save_settings();
        }
        // Below the button, not beside it, so that a long error wraps.
        ui.label(egui::RichText::new(&self.settings_status).weak());

        ui.add_space(14.0);
        ui.separator();
        egui::CollapsingHeader::new("Data sources").default_open(false).show(ui, |ui| {
            let load = self.load_progress.snapshot();
            ui.label(egui::RichText::new(log_heading(&load)).strong());
            progress_grid(ui, &load);
            if let Some(scan) = &scan_log {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(log_heading(scan)).strong());
                progress_grid(ui, scan);
            }
        });
    }

    /// The Home tab's Fissures page (see [`HomeSubTab`]): which active
    /// fissures the panel shows (e.g. only Axi Capture). Same live-apply/
    /// save-on-change behavior as [`Self::home_placement_tab`] — no Save
    /// button, the status line gives the same feedback.
    pub(crate) fn home_fissures_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Fissure filter — leave a row blank to show every fissure.").weak());
        ui.add_space(8.0);

        let filter = &mut self.config.overlay.fissure_filter;
        let before = filter.clone();
        tier_filter_ui(ui, &mut filter.tiers);
        mission_type_filter_ui(ui, &mut filter.mission_types);
        fissure_kind_filter_ui(ui, &mut filter.kinds);

        if *filter != before {
            self.commit_overlay_settings();
        }

        ui.add_space(10.0);
        ui.label(egui::RichText::new(&self.settings_status).weak());
    }

    /// Fire the Home tab's Scan Memory action (#72) on `rt_handle` — never on
    /// the UI thread. Marks `scanning` immediately and resets `scan_status`
    /// to `None` so `home_tab` shows "scanning…" instead of a stale result
    /// from a previous run while this one is in flight.
    pub(crate) fn spawn_scan(&mut self) {
        self.scanning = true;
        *self.scan_status.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let progress = scan_progress_steps();
        *self.scan_progress.lock().unwrap_or_else(|p| p.into_inner()) = Some(progress.clone());

        let scan_status = self.scan_status.clone();
        let client = self.client.clone();
        let saved_account = self.config.account_id.clone();
        let scan_notify = self.scan_notify.clone();
        self.rt_handle.spawn(async move {
            let result = run_memory_scan(&client, saved_account.as_deref(), &progress).await;
            *scan_status.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
            // Wake the background poll loop now rather than leaving the
            // Rivens/Relics & Plan/Sell/Farm/Mastery tabs showing whatever
            // was on disk before this scan for up to `POLL_INTERVAL` — see
            // `PollArgs::scan_notify`'s docs. Fired even on a partial/failed
            // scan since a relics-only or parts-only write still landed
            // fresher data worth picking up.
            scan_notify.notify_one();
        });
    }

    /// Persist the account id text buffer into `self.config`, then delegate
    /// to [`Self::commit_overlay_settings`] for the save + live-apply push —
    /// so a bare "Save" click and a placement/opacity/fissures commit both
    /// go through the same path.
    pub(crate) fn save_settings(&mut self) {
        self.config.account_id = if self.account_id.trim().is_empty() {
            None
        } else {
            Some(self.account_id.trim().to_string())
        };
        self.commit_overlay_settings();
    }

    /// Persist `self.config` to `self.config_path` only — no control-socket
    /// push, unlike [`Self::commit_overlay_settings`]. For fields the overlay
    /// doesn't care about (currently just UI text size): a running overlay
    /// draws its own fixed text, so there's nothing there to live-apply.
    pub(crate) fn save_config_only(&mut self) {
        match self.config.save(&self.config_path) {
            Ok(()) => self.settings_status = "Saved".to_string(),
            Err(e) => self.settings_status = format!("Save failed: {e:#}"),
        }
    }

    /// Pick up an account id written to the config file by something other
    /// than this window, so Home's readout and the Settings field don't keep
    /// showing an outdated value. Only the account id is
    /// synced — every other field here is this window's own to edit — and
    /// only when the file's mtime moved, so an id still being typed isn't
    /// clobbered. This window's own saves change the mtime too, but leave the
    /// on-disk id equal to `self.config`'s, so they're a no-op here.
    pub(crate) fn sync_external_account_id(&mut self) {
        let mtime = config_modified(&self.config_path);
        if mtime == self.config_mtime {
            return;
        }
        self.config_mtime = mtime;
        let Ok(on_disk) = Config::load(&self.config_path) else { return };
        if on_disk.account_id != self.config.account_id {
            self.config.account_id = on_disk.account_id;
            self.account_id = self.config.account_id.clone().unwrap_or_default();
            self.settings_status = "Account id updated from config".to_string();
        }
    }

    /// Run `<self> detect-account` (re-execing this process's own binary),
    /// then reload `self.config` so the detected id appears in the field.
    pub(crate) fn detect_account(&mut self) {
        let bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("wf-lite"));
        let out = std::process::Command::new(&bin).arg("detect-account").output();
        match out {
            Ok(o) if o.status.success() => {
                self.config = Config::load(&self.config_path).unwrap_or_default();
                self.account_id = self.config.account_id.clone().unwrap_or_default();
                self.settings_status = "Detected and saved account id".to_string();
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                let msg = err
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| "see terminal for details".to_string());
                self.settings_status = format!("Detect failed: {msg}");
            }
            Err(e) => self.settings_status = format!("Couldn't run {}: {e}", bin.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_indices_match_the_step_table() {
        let scan = scan_progress_steps().snapshot();
        assert_eq!(scan.steps.len(), scan_step::REFRESH + 1);
        assert_eq!(scan.steps[scan_step::DOWNLOAD].label, "Download your inventory");
    }

    #[test]
    fn scan_stages_walk_the_checklist_and_name_the_host() {
        let p = scan_progress_steps();
        apply_scan_stage(&p, wf_mem::ScanStage::FindingGame);
        assert!(p.snapshot().steps[scan_step::FIND_GAME].state.is_running());

        apply_scan_stage(&p, wf_mem::ScanStage::ReadingMemory { pid: 4242 });
        let s = p.snapshot();
        assert_eq!(s.steps[scan_step::FIND_GAME].state, StepState::Done { detail: "found process 4242".into() });
        assert!(s.steps[scan_step::READ_TOKEN].state.is_running());

        apply_scan_stage(&p, wf_mem::ScanStage::Downloading { host: "api.warframe.com" });
        let s = p.snapshot();
        assert_eq!(s.steps[scan_step::READ_TOKEN].state, StepState::Done { detail: "token found".into() });
        assert_eq!(
            s.steps[scan_step::DOWNLOAD].state,
            StepState::Running { detail: Some("requesting from api.warframe.com".into()) }
        );

        // Falling back to the second host keeps the same step running.
        apply_scan_stage(&p, wf_mem::ScanStage::Downloading { host: "mobile.warframe.com" });
        assert_eq!(
            p.snapshot().steps[scan_step::DOWNLOAD].state,
            StepState::Running { detail: Some("first host failed — trying mobile.warframe.com".into()) }
        );

        // An error lands on the running step; the rest are "not reached".
        p.fail_current("HTTP 403");
        p.finish();
        let s = p.snapshot();
        assert_eq!(s.steps[scan_step::DOWNLOAD].state, StepState::Failed { detail: "HTTP 403".into() });
        assert_eq!(s.steps[scan_step::REFRESH].state, StepState::Skipped { detail: "not reached".into() });
    }
}

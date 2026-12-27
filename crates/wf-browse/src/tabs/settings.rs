//! The Settings tab: the account, scanning the inventory, the overlay, and what
//! was loaded from where.

use crate::*;

#[path = "settings_session.rs"]
mod session;
#[path = "settings_market.rs"]
mod market;

/// Standard Warframe mission types, offered by the fissure-filter's
/// mission-type checkboxes. A curated, not complete, list. The values must be
/// spelled exactly as `wf_data` names mission types, since
/// `FissureFilter::matches` compares by plain string equality: "Extermination",
/// not the in-game menu's "Exterminate".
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

/// One checkbox per `(value, label)`; none ticked means no filter.
fn checkboxes_ui(ui: &mut egui::Ui, title: &str, selected: &mut HashSet<String>, choices: &[(&str, &str)]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(title);
        for (value, label) in choices {
            let mut checked = selected.contains(*value);
            if ui.checkbox(&mut checked, *label).changed() {
                if checked {
                    selected.insert(value.to_string());
                } else {
                    selected.remove(*value);
                }
            }
        }
    });
}

/// The latest Scan Memory run's step list, shared between the UI (which
/// starts a run and renders it) and [`load_and_poll`] (which runs its last step).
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
/// step list (see [`run_memory_scan`]; the last one is run by [`load_and_poll`]).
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
            ("Refresh tabs", "re-read local inventory files"),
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
/// finished; on success the last step ("Refresh tabs") is left for [`load_and_poll`].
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
        Ok(saved) if saved.kept > 0 || matches!(origin, Some(wf_data::cache::Origin::StaleCache { .. })) => {
            progress.warn(step, detail)
        }
        Ok(_) => progress.done(step, detail),
    }
}

/// "Startup data load, finished 3m ago, took 8.2s" or "…, running".
pub(crate) fn log_heading(log: &StepLog) -> String {
    match (log.total(), log.finished_ago()) {
        (Some(took), Some(ago)) => format!(
            "{}, finished {}, took {}",
            log.title,
            wf_data::cache::format_age(ago),
            progress::format_took(took)
        ),
        _ => format!("{}, running", log.title),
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

fn has_problem(log: &StepLog) -> bool {
    log.steps.iter().any(|step| matches!(step.state, StepState::Failed { .. }))
}

impl BrowseApp {
    /// Everything here saves itself when changed; the line under the title says
    /// how that went.
    pub(crate) fn settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new(&self.settings_status).weak());
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            section_title(ui, "Your account and inventory");
            self.account_ui(ui);
            self.scan_ui(ui);
            ui.separator();

            ui.collapsing("Warframe.market API", |ui| market::show(self, ui));
            ui.separator();
            ui.collapsing("Recommendations", |ui| self.recommendations_ui(ui));
            ui.separator();

            section_title(ui, "Overlay");
            self.overlay_ui(ui);
            ui.collapsing("Overlay diagnostics and recent rewards", session::show);
            ui.separator();

            section_title(ui, "Text size of this window");
            let r = ui.add(egui::Slider::new(&mut self.config.ui.font_scale, 0.8..=1.6).text("×"));
            if r.changed() {
                apply_font_scale(ui.ctx(), self.config.ui.font_scale);
            }
            if r.drag_stopped() || r.lost_focus() {
                self.save_config_only();
            }
            ui.separator();

            self.data_sources_ui(ui);
            self.reset_ui(ui);
        });
    }

    fn recommendations_ui(&mut self, ui: &mut egui::Ui) {
        use wf_data::config::Recommendations;
        let prefs = &mut self.config.recommendations;
        let before = *prefs;
        ui.horizontal_wrapped(|ui| {
            for (label, preset) in [
                ("Mastery", Recommendations::mastery()),
                ("Balanced (reset)", Recommendations::default()),
                ("Platinum", Recommendations::platinum()),
            ] {
                if ui.selectable_label(*prefs == preset, label).clicked() {
                    *prefs = preset;
                }
            }
        });
        ui.checkbox(&mut prefs.platinum_first, "Prioritize platinum on reward and relic picker screens");
        ui.add_enabled_ui(!prefs.platinum_first, |ui| {
            ui.add(egui::Slider::new(&mut prefs.mastery_percent, 0..=100).text("Minimum % of top price for mastery"));
        });
        ui.add(egui::Slider::new(&mut prefs.pinned_percent, 1..=100).text("Minimum pinned drop chance (%)"));
        ui.add(egui::Slider::new(&mut prefs.random_percent, 1..=100).text("Minimum random squad chance (%)"));
        ui.add(egui::Slider::new(&mut prefs.squad_plat, 1..=500).text("Save rare drops from this price (p)"));
        ui.add(egui::Slider::new(&mut prefs.squad_copies, 0..=20).text("Copies to keep for needed rares"));
        if *prefs != before {
            prefs.apply();
            self.save_config_only();
        }
    }

    fn account_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Account id");
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.account_id)
                    .hint_text("24 letters and digits")
                    .desired_width(240.0),
            );
            let saved = self.config.account_id.as_deref().unwrap_or_default();
            if field.lost_focus() && self.account_id.trim() != saved {
                self.save_settings();
            }
            let hint = "Finds it in the game's log, or else in the running game's memory";
            if ui.button("Detect").on_hover_text(hint).clicked() {
                self.detect_account();
            }
        });
        if self.account_id.trim().is_empty() {
            ui.colored_label(STALE_COLOR, "Without it, what you have mastered is unknown.");
        }
    }

    /// A click on Scan Memory is the consent it needs, so there is no further
    /// confirmation; a missing permission or game shows up as the scan's error.
    fn scan_ui(&mut self, ui: &mut egui::Ui) {
        // `spawn_scan` clears the last result when it starts a new scan, so a
        // result means that one is done.
        if self.scan_status.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            self.scanning = false;
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.scanning, egui::Button::new("Scan Memory")).clicked() {
                self.spawn_scan();
            }
            if let Some(age) = wf_mem::last_scan_age() {
                ui.label(format!("Last scan {}", wf_data::cache::format_age(age)));
            }
        });
        let log = self.scan_progress.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(Progress::snapshot);
        match log {
            Some(log) => progress_grid(ui, &log),
            None => {
                ui.weak(format!(
                    "Reads the session token from the running game's memory, never writing to it, and downloads your \
                     relics, parts and rivens from DE with it. At most once every {} minutes.",
                    wf_mem::SCAN_COOLDOWN.as_secs() / 60
                ));
            }
        }
    }

    fn overlay_ui(&mut self, ui: &mut egui::Ui) {
        let placement = egui::CollapsingHeader::new("Position and opacity").show(ui, |ui| self.placement_ui(ui));
        self.placement_open = placement.body_returned.is_some();

        let overlay = &mut self.config.overlay;
        let before = (overlay.fissures, overlay.fissure_filter.clone());
        ui.checkbox(&mut overlay.fissures, "Show open Fissures between missions");
        if overlay.fissures {
            ui.weak("Only these Fissures, or all if nothing is ticked:");
            let same = |names: &[&'static str]| -> Vec<(&str, &str)> { names.iter().map(|n| (*n, *n)).collect() };
            let filter = &mut overlay.fissure_filter;
            checkboxes_ui(ui, "Era:", &mut filter.tiers, &same(&TIERS));
            checkboxes_ui(ui, "Mission:", &mut filter.mission_types, &same(&MISSION_TYPES));
            let kinds = [("Normal", "Normal"), ("SteelPath", "Steel Path"), ("VoidStorm", "Void Storm")];
            checkboxes_ui(ui, "Kind:", &mut filter.kinds, &kinds);
        }
        if before != (overlay.fissures, overlay.fissure_filter.clone()) {
            self.commit_overlay_settings();
        }

        ui.horizontal_wrapped(|ui| {
            ui.label("To show and hide it with a key, bind this command in KDE:");
            ui.code("wf-lite toggle");
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text("wf-lite toggle".to_string());
                self.settings_status = "Copied command".to_string();
            }
            if ui.button("Open KDE shortcuts").clicked() {
                open_kde_shortcuts(&mut self.settings_status);
            }
        });
    }

    /// Opens by itself if something failed to load.
    fn data_sources_ui(&self, ui: &mut egui::Ui) {
        let load = self.load_progress.snapshot();
        let title = if has_problem(&load) { "Data sources: some failed to load" } else { "Data sources" };
        egui::CollapsingHeader::new(title).id_salt("data_sources").default_open(has_problem(&load)).show(ui, |ui| {
            ui.weak(log_heading(&load));
            progress_grid(ui, &load);
        });
    }

    /// Deleting every scanned relic (ADR-0010).
    fn reset_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Delete scanned relics").show(ui, |ui| {
            ui.label("Forgets every relic count, until the next scan finds them again.");
            ui.checkbox(&mut self.reset_confirm, "Yes, delete all scanned relics");
            if ui.add_enabled(self.reset_confirm, egui::Button::new("Delete")).clicked() {
                self.reset_confirm = false;
                let inventory = OwnedInventory::open();
                self.settings_status = match inventory.reset_relics() {
                    Ok(()) => "Deleted all scanned relics".to_string(),
                    Err(e) => format!("Could not delete the scanned relics: {e:#}"),
                };
                self.reread_owned_relics(&inventory);
            }
        });
    }

    /// Start a memory scan in the background.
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
            // Even after a failed scan, which may still have saved a part.
            scan_notify.notify_one();
        });
    }

    /// Persist the account id text buffer into `self.config`, then delegate
    /// to [`Self::commit_overlay_settings`].
    pub(crate) fn save_settings(&mut self) {
        self.config.account_id = if self.account_id.trim().is_empty() {
            None
        } else {
            Some(self.account_id.trim().to_string())
        };
        self.commit_overlay_settings();
    }

    /// Save fields that do not require a control socket command.
    pub(crate) fn save_config_only(&mut self) {
        match self.config.save(&self.config_path) {
            Ok(()) => self.settings_status = "Saved".to_string(),
            Err(e) => self.settings_status = format!("Save failed: {e:#}"),
        }
    }

    /// Follow saved changes without overwriting an account id still being typed.
    pub(crate) fn sync_external_config(&mut self) {
        let mtime = config_modified(&self.config_path);
        if mtime == self.config_mtime {
            return;
        }
        self.config_mtime = mtime;
        let Ok(on_disk) = Config::load(&self.config_path) else { return };
        self.config.market_mode = on_disk.market_mode;
        if on_disk.recommendations != self.config.recommendations {
            self.config.recommendations = on_disk.recommendations;
            on_disk.recommendations.apply();
        }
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

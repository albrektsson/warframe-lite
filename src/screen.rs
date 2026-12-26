//! What the live overlay shows right now.
//!
//! Everything that can influence the panel — a detected reward screen, a relic
//! scan, the game's log, the control socket, the world-state poll — reports to
//! one [`Screen`]; [`Screen::panel`] alone decides what wins. Time is passed in
//! and nothing here touches Wayland, so every rule is testable as a sequence of
//! calls.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use wf_data::config::control::{LiveOverlaySettings, DEMO_LEASE};
use wf_data::worldstate::{FissureFilter, WorldState};
use wf_overlay::{RewardRow, ScanProgress};

/// How long a detected reward screen stays up — a little longer than the
/// game's own 15s selection timer.
const REWARD_DISPLAY: Duration = Duration::from_secs(20);

/// How long demo mode shows each of its panels before cycling to the next.
const DEMO_CYCLE: Duration = Duration::from_secs(4);

/// One panel to render.
#[derive(Debug, PartialEq)]
pub(crate) enum Panel<'a> {
    /// Nothing: fully transparent and click-through.
    Blank,
    Reward(&'a [RewardRow]),
    Scanning(ScanProgress),
    Fissures { world: &'a WorldState, filter: Option<&'a FissureFilter>, api_unreachable: bool },
}

/// Curated panels demo mode cycles through, so a settings UI can preview
/// placement and opacity without a live reward drop or live fissures.
pub(crate) struct DemoPanels {
    pub(crate) reward_rows: Vec<RewardRow>,
    pub(crate) fissures: WorldState,
}

/// Demo mode is a lease (#125, see [`DEMO_LEASE`]): on for as long as `demo-on`
/// keeps arriving.
struct Demo {
    renewed: Instant,
    /// `None` while the panels are still being fetched.
    panels: Option<(Instant, DemoPanels)>,
}

/// Where the player is, according to `EE.log` (issue #89's design).
#[derive(Default)]
struct Session {
    logged_in: bool,
    in_mission: bool,
    /// A mission's info has loaded, so the next level connected is that
    /// mission rather than a hub.
    mission_pending: bool,
}

pub(crate) struct Screen {
    visible: bool,
    settings: LiveOverlaySettings,
    reward: Option<(Instant, Vec<RewardRow>)>,
    demo: Option<Demo>,
    scan: Option<ScanProgress>,
    /// `None` if there is no log to follow; fissures then show regardless.
    session: Option<Session>,
    world: WorldState,
    api_unreachable: bool,
}

impl Screen {
    pub(crate) fn new(settings: LiveOverlaySettings) -> Self {
        Self {
            visible: true,
            settings,
            reward: None,
            demo: None,
            scan: None,
            session: None,
            world: WorldState::default(),
            api_unreachable: false,
        }
    }

    /// What to show at `now`, most urgent first:
    ///
    /// 1. a live reward screen — time-critical, and proof the player is in the
    ///    game rather than previewing settings;
    /// 2. demo mode;
    /// 3. an in-progress relic scan;
    /// 4. fissures, if enabled, once logged in and outside a mission.
    pub(crate) fn panel(&self, now: Instant) -> Panel<'_> {
        if !self.visible {
            return Panel::Blank;
        }
        if let Some(rows) = self.reward(now) {
            return Panel::Reward(rows);
        }
        if let Some((started, panels)) = self.demo_panels(now) {
            let cycle = now.saturating_duration_since(started).as_secs() / DEMO_CYCLE.as_secs();
            return if cycle.is_multiple_of(2) {
                Panel::Reward(&panels.reward_rows)
            } else {
                // Unfiltered: the preview is of the panel's full look.
                Panel::Fissures { world: &panels.fissures, filter: None, api_unreachable: false }
            };
        }
        if let Some(progress) = self.scan {
            return Panel::Scanning(progress);
        }
        let on_hub = self.session.as_ref().is_none_or(|s| s.logged_in && !s.in_mission);
        if self.settings.fissures && on_hub {
            return Panel::Fissures {
                world: &self.world,
                filter: Some(&self.settings.fissure_filter),
                api_unreachable: self.api_unreachable,
            };
        }
        Panel::Blank
    }

    /// [`Self::panel`], drawn.
    pub(crate) fn render(&self, now: Instant, font: &wf_overlay::render::Font, (w, h): (u32, u32)) -> wf_overlay::Canvas {
        let mut canvas = match self.panel(now) {
            Panel::Blank => wf_overlay::Canvas::new(w, h),
            Panel::Reward(rows) => wf_overlay::render_reward_panel(rows, font).embed(w, h),
            Panel::Scanning(progress) => wf_overlay::render_relic_scanning_panel(progress, font).embed(w, h),
            Panel::Fissures { world, filter, api_unreachable } => {
                let everything = FissureFilter::default();
                wf_overlay::render_panel(world, font, filter.unwrap_or(&everything), api_unreachable).embed(w, h)
            }
        };
        canvas.scale_alpha(self.settings.opacity);
        canvas
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Flip visibility, returning the new state.
    pub(crate) fn toggle(&mut self) -> bool {
        self.visible = !self.visible;
        self.visible
    }

    /// How opaque to draw things over the game; `None` if the overlay is hidden.
    pub(crate) fn opacity(&self) -> Option<f32> {
        self.visible.then_some(self.settings.opacity)
    }

    pub(crate) fn settings(&self) -> &LiveOverlaySettings {
        &self.settings
    }

    pub(crate) fn apply_settings(&mut self, settings: LiveOverlaySettings) {
        self.settings = settings;
    }

    /// A reward screen first seen at `seen` says `rows`.
    pub(crate) fn show_reward(&mut self, seen: Instant, rows: Vec<RewardRow>) {
        if self.reward.as_ref().is_none_or(|(current, _)| seen >= *current) {
            self.reward = Some((seen, rows));
        }
    }

    /// The reward screen's rows, while they're still current.
    pub(crate) fn reward(&self, now: Instant) -> Option<&[RewardRow]> {
        let (seen, rows) = self.reward.as_ref()?;
        (now.saturating_duration_since(*seen) < REWARD_DISPLAY).then_some(rows)
    }

    /// Progress of a running relic scan; `None` once it ends.
    pub(crate) fn set_scan(&mut self, progress: Option<ScanProgress>) {
        self.scan = progress;
    }

    /// The latest world state, or `None` if it couldn't be fetched — the last
    /// known one then stays up, marked as such.
    pub(crate) fn set_world(&mut self, fetched: Option<WorldState>) {
        self.api_unreachable = fetched.is_none();
        if let Some(world) = fetched {
            self.world = world;
        }
    }

    /// Follow the game's log from here on: fissures wait for a login.
    pub(crate) fn follow_log(&mut self) {
        self.session = Some(Session::default());
    }

    /// An event from the game's log.
    pub(crate) fn log_event(&mut self, event: &crate::ee_log::Event) {
        use crate::ee_log::Event;
        let Some(session) = &mut self.session else { return };
        match event {
            Event::LoggedIn(_) => session.logged_in = true,
            Event::MissionInfoSeen => session.mission_pending = true,
            Event::LevelConnected => session.in_mission = std::mem::take(&mut session.mission_pending),
            _ => {}
        }
    }

    /// Start demo mode or renew its lease. Returns whether the caller must now
    /// fetch the panels and hand them to [`Self::demo_ready`].
    pub(crate) fn demo_on(&mut self, now: Instant) -> bool {
        // A build still in flight is kept even past its lease, so renewals
        // arriving meanwhile never start a second one.
        if let Some(demo) = &mut self.demo {
            if demo.panels.is_none() || now.saturating_duration_since(demo.renewed) <= DEMO_LEASE {
                demo.renewed = now;
                return false;
            }
        }
        self.demo = Some(Demo { renewed: now, panels: None });
        true
    }

    /// The fetch [`Self::demo_on`] asked for finished; `None` if it failed.
    /// Ignored if demo mode was switched off meanwhile.
    pub(crate) fn demo_ready(&mut self, now: Instant, panels: Option<DemoPanels>) {
        match (panels, &mut self.demo) {
            (Some(panels), Some(demo)) => demo.panels = Some((now, panels)),
            _ => self.demo = None,
        }
    }

    pub(crate) fn demo_off(&mut self) {
        self.demo = None;
    }

    fn demo_panels(&self, now: Instant) -> Option<(Instant, &DemoPanels)> {
        let demo = self.demo.as_ref()?;
        let (started, panels) = demo.panels.as_ref()?;
        (now.saturating_duration_since(demo.renewed) <= DEMO_LEASE).then_some((*started, panels))
    }
}

/// The one [`Screen`], shared by the overlay's tasks.
#[derive(Clone)]
pub(crate) struct SharedScreen(Arc<(Mutex<Screen>, tokio::sync::Notify)>);

impl SharedScreen {
    pub(crate) fn new(screen: Screen) -> Self {
        Self(Arc::new((Mutex::new(screen), tokio::sync::Notify::new())))
    }

    /// [`Screen::show_reward`], drawn at once.
    pub(crate) fn show_reward(&self, seen: Instant, rows: Vec<RewardRow>) {
        self.lock().show_reward(seen, rows);
        self.0.1.notify_one();
    }

    /// Wait for something that can't wait for the next regular redraw.
    pub(crate) async fn urgent(&self) {
        self.0.1.notified().await;
    }

    /// Held only for one update or one render. A panic elsewhere doesn't take
    /// the overlay down: every update leaves the screen consistent.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Screen> {
        self.0.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ee_log::Event;

    fn screen() -> Screen {
        Screen::new(LiveOverlaySettings::from(&wf_data::config::OverlayConfig { fissures: true, ..Default::default() }))
    }

    fn row(name: &str) -> RewardRow {
        RewardRow {
            name: name.into(),
            plat: None,
            best_pick: true,
            mastered: false,
            owned_count: None,
            vaulted: false,
            wishlisted: false,
        }
    }

    fn demo() -> DemoPanels {
        DemoPanels { reward_rows: vec![row("demo")], fissures: WorldState::default() }
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn shows_fissures(s: &Screen, now: Instant) -> bool {
        matches!(s.panel(now), Panel::Fissures { filter: Some(_), .. })
    }

    #[test]
    fn the_most_urgent_panel_wins() {
        let t = Instant::now();
        let mut s = screen();
        assert!(shows_fissures(&s, t));
        s.set_scan(Some(ScanProgress::default()));
        assert_eq!(s.panel(t), Panel::Scanning(ScanProgress::default()));
        assert!(s.demo_on(t));
        s.demo_ready(t, Some(demo()));
        assert_eq!(s.panel(t), Panel::Reward(&[row("demo")]));
        s.show_reward(t, vec![row("real")]);
        assert_eq!(s.panel(t), Panel::Reward(&[row("real")]));
        s.set_visible(false);
        assert_eq!(s.panel(t), Panel::Blank);
    }

    #[test]
    fn late_prices_can_update_only_the_current_screen() {
        let mut s = screen();
        let t = Instant::now();
        s.show_reward(t, vec![row("old")]);
        s.show_reward(t + secs(1), vec![row("new")]);
        s.show_reward(t + secs(1), vec![row("updated")]);
        s.show_reward(t, vec![row("late")]);
        assert_eq!(s.reward(t + secs(2)), Some([row("updated")].as_slice()));
    }

    #[test]
    fn a_reward_gives_way_once_its_time_is_up() {
        let t = Instant::now();
        let mut s = screen();
        s.show_reward(t, vec![row("real")]);
        assert!(s.reward(t + REWARD_DISPLAY - secs(1)).is_some());
        assert!(s.reward(t + REWARD_DISPLAY).is_none());
        assert!(shows_fissures(&s, t + REWARD_DISPLAY));
    }

    #[test]
    fn fissures_wait_for_login_and_hide_during_missions() {
        let t = Instant::now();
        let mut s = screen();
        s.follow_log();
        assert_eq!(s.panel(t), Panel::Blank);
        s.log_event(&Event::LoggedIn("Tenno".into()));
        assert!(shows_fissures(&s, t));
        s.log_event(&Event::MissionInfoSeen);
        assert!(shows_fissures(&s, t), "still loading");
        s.log_event(&Event::HostMigration);
        s.log_event(&Event::LevelConnected);
        assert_eq!(s.panel(t), Panel::Blank);
        s.log_event(&Event::LevelConnected); // back to a hub
        assert!(shows_fissures(&s, t));
    }

    #[test]
    fn fissures_can_be_switched_off_live() {
        let mut s = screen();
        s.apply_settings(LiveOverlaySettings { fissures: false, ..s.settings().clone() });
        assert_eq!(s.panel(Instant::now()), Panel::Blank);
    }

    #[test]
    fn a_failed_refresh_keeps_the_last_fissures_and_says_so() {
        let mut s = screen();
        s.set_world(None);
        assert!(matches!(s.panel(Instant::now()), Panel::Fissures { api_unreachable: true, .. }));
        s.set_world(Some(WorldState::default()));
        assert!(matches!(s.panel(Instant::now()), Panel::Fissures { api_unreachable: false, .. }));
    }

    #[test]
    fn demo_mode_cycles_its_panels_for_as_long_as_it_is_renewed() {
        let t = Instant::now();
        let mut s = screen();
        assert!(s.demo_on(t));
        assert!(!s.demo_on(t), "one fetch at a time");
        s.demo_ready(t, Some(demo()));
        assert!(!s.demo_on(t + secs(3)));
        assert_eq!(s.panel(t + secs(3)), Panel::Reward(&[row("demo")]));
        assert!(matches!(s.panel(t + secs(4)), Panel::Fissures { filter: None, .. }));
        // The last renewal was at 3s.
        let lapsed = t + secs(3) + DEMO_LEASE + Duration::from_millis(1);
        assert!(shows_fissures(&s, lapsed));
        assert!(s.demo_on(lapsed), "a lapsed demo starts afresh");
    }

    #[test]
    fn switching_demo_mode_off_during_its_fetch_sticks() {
        let t = Instant::now();
        let mut s = screen();
        assert!(s.demo_on(t));
        s.demo_off();
        s.demo_ready(t, Some(demo()));
        assert!(shows_fissures(&s, t));
        // A failed fetch can be tried again.
        assert!(s.demo_on(t));
        s.demo_ready(t, None);
        assert!(s.demo_on(t));
    }
}

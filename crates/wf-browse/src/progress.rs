//! A shared, step-by-step progress log for long-running background work — the
//! startup data load and Scan Memory — so the UI can show *what* is
//! happening (and whether it's a local file read or a request to a named
//! third-party host) instead of a bare "Loading…".
//!
//! The background task owns a [`Progress`] handle and moves each step through
//! [`StepState`]; the UI thread takes a [`Progress::snapshot`] every frame and
//! renders it (see `BrowseApp::progress_grid`). Steps are declared up front so
//! pending work is visible before it starts.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One step's state. `detail` is a short human-readable result or live
/// sub-progress (e.g. `"from cache (2h old)"`, `"41 / 112"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Running { detail: Option<String> },
    Done { detail: String },
    /// Finished, but with a degraded result worth flagging (e.g. a download
    /// failed and a stale cache was used instead).
    Warn { detail: String },
    Failed { detail: String },
    /// Deliberately not run (e.g. no account id configured).
    Skipped { detail: String },
}

impl StepState {
    pub fn is_running(&self) -> bool {
        matches!(self, StepState::Running { .. })
    }
}

#[derive(Debug, Clone)]
pub struct Step {
    /// What the step does, e.g. "Relic drop tables".
    pub label: String,
    /// Where its data can come from, e.g. "local cache, or WFCD on
    /// raw.githubusercontent.com" — always names a host when the step may
    /// make a network request.
    pub source: String,
    pub state: StepState,
    started: Option<Instant>,
    /// How long the step ran, once it has finished.
    pub took: Option<Duration>,
}

/// A titled list of [`Step`]s plus overall timing.
#[derive(Debug, Clone)]
pub struct StepLog {
    pub title: String,
    pub steps: Vec<Step>,
    started: Instant,
    /// Total duration and when it ended, once [`Progress::finish`] ran.
    finished: Option<(Duration, Instant)>,
}

impl StepLog {
    pub fn is_finished(&self) -> bool {
        self.finished.is_some()
    }

    /// Total run time once finished.
    pub fn total(&self) -> Option<Duration> {
        self.finished.map(|(d, _)| d)
    }

    /// How long ago the run finished.
    pub fn finished_ago(&self) -> Option<Duration> {
        self.finished.map(|(_, at)| at.elapsed())
    }

    /// Steps done so far (any terminal state) out of the total.
    pub fn counts(&self) -> (usize, usize) {
        let done = self.steps.iter().filter(|s| !matches!(s.state, StepState::Pending | StepState::Running { .. })).count();
        (done, self.steps.len())
    }
}

/// Shared handle onto a [`StepLog`]. Cheap to clone; every method locks
/// briefly and never panics on a poisoned lock.
#[derive(Debug, Clone)]
pub struct Progress(Arc<Mutex<StepLog>>);

impl Progress {
    /// A new log titled `title` with every `(label, source)` step pending.
    pub fn new(title: &str, steps: &[(&str, &str)]) -> Self {
        let steps = steps
            .iter()
            .map(|(label, source)| Step {
                label: label.to_string(),
                source: source.to_string(),
                state: StepState::Pending,
                started: None,
                took: None,
            })
            .collect();
        Self(Arc::new(Mutex::new(StepLog {
            title: title.to_string(),
            steps,
            started: Instant::now(),
            finished: None,
        })))
    }

    fn with<R>(&self, f: impl FnOnce(&mut StepLog) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }

    pub fn snapshot(&self) -> StepLog {
        self.with(|l| l.clone())
    }

    /// Mark step `i` running (an out-of-range `i` is ignored).
    pub fn start(&self, i: usize) {
        self.with(|l| {
            if let Some(s) = l.steps.get_mut(i) {
                s.state = StepState::Running { detail: None };
                s.started = Some(Instant::now());
            }
        });
    }

    /// Update a running step's live detail, e.g. `"41 / 112"`.
    pub fn detail(&self, i: usize, detail: impl Into<String>) {
        let detail = detail.into();
        self.with(|l| {
            if let Some(s) = l.steps.get_mut(i) {
                if s.state.is_running() {
                    s.state = StepState::Running { detail: Some(detail) };
                }
            }
        });
    }

    fn end(&self, i: usize, state: StepState) {
        self.with(|l| {
            if let Some(s) = l.steps.get_mut(i) {
                s.took = s.started.map(|t| t.elapsed());
                s.state = state;
            }
        });
    }

    pub fn done(&self, i: usize, detail: impl Into<String>) {
        self.end(i, StepState::Done { detail: detail.into() });
    }

    pub fn warn(&self, i: usize, detail: impl Into<String>) {
        self.end(i, StepState::Warn { detail: detail.into() });
    }

    pub fn fail(&self, i: usize, detail: impl Into<String>) {
        self.end(i, StepState::Failed { detail: detail.into() });
    }

    pub fn skip(&self, i: usize, detail: impl Into<String>) {
        self.end(i, StepState::Skipped { detail: detail.into() });
    }

    /// End step `i` according to where a cached catalogue came from: a stale
    /// fallback is a warning, anything else done. `extra` (e.g. an item
    /// count) is appended to the origin's description.
    pub fn origin(&self, i: usize, origin: &wf_data::cache::Origin, extra: &str) {
        let mut detail = origin.describe();
        if !extra.is_empty() {
            detail = format!("{detail} — {extra}");
        }
        match origin {
            wf_data::cache::Origin::StaleCache { .. } => self.warn(i, detail),
            _ => self.done(i, detail),
        }
    }

    /// Fail whichever step is currently running with `error` — or, if none
    /// is, the first still-pending one (e.g. an error raised before the
    /// first step even started, like a cooldown).
    pub fn fail_current(&self, error: impl Into<String>) {
        let error = error.into();
        let i = self.with(|l| {
            l.steps
                .iter()
                .position(|s| s.state.is_running())
                .or_else(|| l.steps.iter().position(|s| s.state == StepState::Pending))
        });
        if let Some(i) = i {
            self.fail(i, error);
        }
    }

    /// Mark the whole run finished; any step still pending is marked
    /// skipped ("not reached") so nothing looks stuck.
    pub fn finish(&self) {
        self.with(|l| {
            for s in &mut l.steps {
                if matches!(s.state, StepState::Pending | StepState::Running { .. }) {
                    s.took = s.started.map(|t| t.elapsed());
                    s.state = StepState::Skipped { detail: "not reached".to_string() };
                }
            }
            l.finished = Some((l.started.elapsed(), Instant::now()));
        });
    }
}

/// Human-readable step duration: `"0.4s"`, `"12s"`, `"2m 5s"`.
pub fn format_took(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10.0 {
        format!("{s:.1}s")
    } else if s < 60.0 {
        format!("{}s", d.as_secs())
    } else {
        format!("{}m {}s", d.as_secs() / 60, d.as_secs() % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_steps() -> Progress {
        Progress::new("Test", &[("A", "local"), ("B", "api.example.com")])
    }

    #[test]
    fn steps_start_pending_and_move_through_states() {
        let p = two_steps();
        assert_eq!(p.snapshot().steps[0].state, StepState::Pending);
        p.start(0);
        p.detail(0, "3 / 10");
        assert_eq!(p.snapshot().steps[0].state, StepState::Running { detail: Some("3 / 10".into()) });
        p.done(0, "10 items");
        let s = p.snapshot();
        assert_eq!(s.steps[0].state, StepState::Done { detail: "10 items".into() });
        assert!(s.steps[0].took.is_some());
        assert_eq!(s.counts(), (1, 2));
    }

    #[test]
    fn detail_is_ignored_once_a_step_has_ended() {
        let p = two_steps();
        p.start(0);
        p.done(0, "ok");
        p.detail(0, "late update");
        assert_eq!(p.snapshot().steps[0].state, StepState::Done { detail: "ok".into() });
    }

    #[test]
    fn origin_maps_a_stale_fallback_to_a_warning() {
        let p = two_steps();
        p.origin(0, &wf_data::cache::Origin::Cache { age: Duration::from_secs(120) }, "5 items");
        p.origin(
            1,
            &wf_data::cache::Origin::StaleCache { age: Duration::from_secs(120), error: "HTTP 503".into() },
            "",
        );
        let s = p.snapshot();
        assert_eq!(s.steps[0].state, StepState::Done { detail: "from cache (2m old) — 5 items".into() });
        assert!(matches!(&s.steps[1].state, StepState::Warn { detail } if detail.contains("HTTP 503")));
    }

    #[test]
    fn fail_current_targets_the_running_step_else_the_first_pending() {
        let p = two_steps();
        p.fail_current("cooldown");
        assert_eq!(p.snapshot().steps[0].state, StepState::Failed { detail: "cooldown".into() });

        let p = two_steps();
        p.start(0);
        p.done(0, "ok");
        p.start(1);
        p.fail_current("HTTP 403");
        assert_eq!(p.snapshot().steps[1].state, StepState::Failed { detail: "HTTP 403".into() });
    }

    #[test]
    fn finish_marks_leftover_steps_not_reached() {
        let p = two_steps();
        p.start(0);
        p.fail(0, "boom");
        p.finish();
        let s = p.snapshot();
        assert!(s.is_finished());
        assert_eq!(s.steps[1].state, StepState::Skipped { detail: "not reached".into() });
        assert!(s.total().is_some());
    }

    #[test]
    fn format_took_scales_units() {
        assert_eq!(format_took(Duration::from_millis(420)), "0.4s");
        assert_eq!(format_took(Duration::from_secs(12)), "12s");
        assert_eq!(format_took(Duration::from_secs(125)), "2m 5s");
    }
}

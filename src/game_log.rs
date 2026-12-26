//! Reading `EE.log`: keeping the overlay's screen state current, and the log diagnostics commands.

use std::time::Duration;

use anyhow::Result;

use crate::screen::SharedScreen;

/// Parse the entire EE.log history and report parse coverage and event counts.
/// Validates the line parser against thousands of real lines.
pub(crate) fn log_stats(ee_log: Option<std::path::PathBuf>) -> Result<()> {
    let Some(path) = ee_log else {
        anyhow::bail!("no EE.log to analyze");
    };
    let bytes = std::fs::read(&path)?;
    let text = String::from_utf8_lossy(&bytes);

    let (mut total, mut parsed) = (0usize, 0usize);
    let mut by_subsystem: std::collections::BTreeMap<String, usize> = Default::default();
    let mut events: Vec<crate::ee_log::Event> = Vec::new();

    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        total += 1;
        if let Some(parsed_line) = crate::ee_log::parse_line(line) {
            parsed += 1;
            *by_subsystem.entry(parsed_line.subsystem.to_string()).or_default() += 1;
            if let Some(ev) = crate::ee_log::classify(&parsed_line) {
                events.push(ev);
            }
        }
    }

    println!("\n== EE.log stats ==");
    println!(
        "  lines: {total}  parsed: {parsed} ({:.1}%)  unparsed (continuations): {}",
        100.0 * parsed as f64 / total.max(1) as f64,
        total - parsed
    );
    println!("  by subsystem:");
    for (sub, n) in &by_subsystem {
        println!("    {sub:<8} {n}");
    }
    println!("  recognized events: {}", events.len());
    for ev in &events {
        println!("    {ev:?}");
    }
    Ok(())
}

/// Follow EE.log live and print recognized events as they occur. Runs until the
/// process is interrupted.
pub(crate) fn log_watch(ee_log: Option<std::path::PathBuf>) -> Result<()> {
    let Some(path) = ee_log else {
        anyhow::bail!("no EE.log to watch");
    };
    println!("\n== Watching EE.log (Ctrl-C to stop) ==");
    let mut tailer = crate::ee_log::LogTailer::from_end(&path);
    loop {
        let mut saw_event = false;
        for line in tailer.poll()? {
            if let Some(ev) = crate::ee_log::event_from_line(&line) {
                saw_event = true;
                println!("  event: {ev:?}   ⟵  {line}");
            }
        }
        if !saw_event {
            // Nothing recognized this tick; keep polling.
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// How recently `EE.log` must have been written for its existing contents to
/// describe the session running now. The game only truncates the log well past
/// the launcher, so an overlay started at the launcher finds the *previous*
/// session's `Logged in` line still there.
const STALE_LOG: Duration = Duration::from_secs(30);

/// Feed `screen` the game's log: first what the running session has already
/// written, so an overlay (re)started mid-session or mid-mission knows where
/// the player is, then each new line. Independent of relic auto-detection.
pub(crate) async fn follow_game_log(ee_log: std::path::PathBuf, screen: SharedScreen) {
    const POLL_INTERVAL: Duration = Duration::from_secs(1);

    // Created before the read below, so a line written in between is replayed
    // rather than lost — replaying a transition lands on the same state.
    let mut tailer = crate::ee_log::LogTailer::from_end(&ee_log);
    let fresh = std::fs::metadata(&ee_log)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| m.elapsed().ok())
        .is_some_and(|age| age < STALE_LOG);
    if fresh {
        // Lossy: a stray non-UTF-8 byte mid-log mustn't void the whole read.
        if let Ok(bytes) = std::fs::read(&ee_log) {
            replay_log(&String::from_utf8_lossy(&bytes), &screen);
        }
    }
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        for line in tailer.poll().unwrap_or_default() {
            replay_log(&line, &screen);
        }
    }
}

fn replay_log(text: &str, screen: &SharedScreen) {
    let events: Vec<_> = text.lines().filter_map(crate::ee_log::event_from_line).collect();
    let mut screen = screen.lock();
    events.iter().for_each(|event| screen.log_event(event));
}

#[cfg(test)]
mod replay_log_tests {
    use super::{replay_log, SharedScreen};
    use crate::screen::{Panel, Screen};

    const LOGIN: &str = "18.148 Sys [Info]: Logged in Tenno";
    const MISSION: &str = "\
3933.9 Sys [Info]: Client loaded {\"name\":\"SolNode232_ActiveMission\"} with MissionInfo:
3938.0 Sys [Info]: ===[ Game successfully connected to: /Lotus/Levels/Proc/Zariman/ZarimanDirectionalSurvival/L.lp ]===";
    const HUB: &str = "\
4700.0 Sys [Info]: ===[ Game successfully connected to: /Lotus/Levels/Proc/TheNewWar/PartTwo/TNWDrifterCampMain/BoC8ACA.lp ]===";

    fn fissures_shown_after(lines: &[&str]) -> bool {
        let overlay = wf_data::config::OverlayConfig { fissures: true, ..Default::default() };
        let screen = SharedScreen::new(Screen::new((&overlay).into()));
        screen.lock().follow_log();
        replay_log(&lines.join("\n"), &screen);
        let screen = screen.lock();
        screen.panel(std::time::Instant::now()) != Panel::Blank
    }

    #[test]
    fn an_overlay_started_mid_session_picks_up_where_the_player_is() {
        assert!(!fissures_shown_after(&[]));
        assert!(!fissures_shown_after(&[HUB]), "not logged in yet");
        assert!(fissures_shown_after(&[LOGIN, HUB]));
        assert!(!fissures_shown_after(&[LOGIN, HUB, MISSION]));
        assert!(fissures_shown_after(&[LOGIN, HUB, MISSION, HUB]));
    }
}

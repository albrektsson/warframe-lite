//! Regression test for the Void Relics grid scanner against real captured
//! frames (`tests/fixtures/ocr/`). This guards the calibration: a mis-set region
//! silently reads *zero* cards (the bug these fixtures were added to catch), so
//! the test asserts a healthy fraction of known relics still resolve.
//!
//! Run the real CLI with an isolated catalogue. Keep the other relic names
//! in the fixture because competing matches affect whether OCR abstains.

use std::path::PathBuf;
use std::process::Command;

/// Every relic in view in the reference frame, read off it by eye, with its
/// count. The top row's badges are scrolled out of view, so those have none.
const VOID_RELICS: &str = "\
Lith N5 [Radiant] ?, Lith N19 ?, Lith P3 [Radiant] ?, Lith S8 [Radiant] ?, Lith W3 ?, Meso A9 ?, Meso C9 ?, Meso D8 ?,
Meso P13 6, Meso V12 6, Meso V15 6, Neo D5 6, Axi C6 5, Axi G5 5, Axi L6 5, Axi N10 5,
Axi O5 5, Axi T10 5, Axi Y1 5, Lith G12 5, Lith M4 5, Lith N14 5, Lith P5 [Radiant] 5, Lith P8 5,
Lith T6 5, Lith W4 5, Meso G2 5, Meso I2 5, Meso L4 5, Neo A5 5, Neo D9 5, Neo G8 5";

/// The same for a capture of the in-mission relic picker (2026-12-25, issue
/// #124), blacked out except for its cards and the rewards panel beside them.
/// Neo T2's badge is pushed down by its "Last Equipped" label.
const PICKER: &str = "\
Neo T2 ?, Neo M3 56, Neo P1 56, Neo Z5 56, Neo R4 55, Neo A3 52,
Neo N13 24, Neo D2 21, Neo I2 20, Neo T3 20, Neo C2 18, Neo K5 15, Neo C7 14,
Neo S14 14, Neo E2 12, Neo G3 12, Neo L2 12, Neo C3 11, Neo N14 11, Neo Z6 11,
Neo B7 10, Neo C6 10, Neo N15 10, Neo S17 10, Neo A11 9, Neo A16 9, Neo B6 9";

fn test_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("warframe-lite");
    std::fs::create_dir(&dir).unwrap();
    let relics: Vec<_> = include_str!("fixtures/ocr/relic-names.txt")
        .lines()
        .map(|display| {
            let (tier, code) = display.split_once(' ').unwrap();
            wf_relic::relics::RelicInfo {
                tier: tier.into(),
                code: code.into(),
                display: display.into(),
                rewards: Vec::new(),
            }
        })
        .collect();
    wf_data::cache::Store::at(dir)
        .save(wf_relic::relics::CACHE_FILE, &relics)
        .unwrap();
    home
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ocr").join(name)
}

/// Scan `image` with `wf-lite relic-grid-file`. One frame may leave a few of
/// the `expected` cards unread, but must not get any wrong.
fn assert_reads(image: PathBuf, flags: &[&str], expected: &str) {
    let home = test_home();
    let out = Command::new(env!("CARGO_BIN_EXE_wf-lite"))
        .env("XDG_CACHE_HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .arg("relic-grid-file")
        .arg(image)
        .args(flags)
        .output()
        .expect("run wf-lite relic-grid-file");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "relic-grid-file exited with {}\n{stdout}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    // Only the final observations, not the per-slot debug lines above them.
    // "Neo M3   [Intact] x56" becomes ("Neo M3", "56"), as in `expected`.
    let read: Vec<(String, &str)> = stdout
        .split_once("card observations:")
        .map_or("", |(_, observations)| observations)
        .lines()
        .filter_map(|line| line.split_once(']'))
        .map(|(relic, count)| {
            let relic = format!("{relic}]").split_whitespace().collect::<Vec<_>>().join(" ");
            (relic.replace(" [Intact]", ""), count.trim().strip_prefix('x').unwrap_or(count.trim()))
        })
        .collect();
    let expected: Vec<(&str, &str)> =
        expected.split(',').map(|card| card.trim().rsplit_once(' ').unwrap()).collect();

    let mut complete = std::collections::HashSet::new();
    for (relic, count) in &read {
        let (_, truth) = expected
            .iter()
            .find(|(name, _)| name == relic)
            .unwrap_or_else(|| panic!("{relic} isn't in the picture\n{stdout}"));
        if *count == "badge unreadable (abstain)" {
            if *truth == "?" {
                complete.insert(relic);
            }
        } else {
            assert_eq!(count, truth, "count of {relic}\n{stdout}");
            complete.insert(relic);
        }
    }
    let complete = complete.len();
    assert!(
        complete * 10 >= expected.len() * 8,
        "only {complete} of {} cards read completely — calibration regressed.\n{stdout}",
        expected.len()
    );
}

#[test]
fn reads_the_void_relics_screen() {
    assert_reads(fixture("Screenshot_20260731_114749.png"), &[], VOID_RELICS);
}

#[test]
fn reads_the_relic_picker() {
    assert_reads(fixture("relic-picker-3440x1440.png"), &["--picker"], PICKER);
}

#[test]
fn reads_the_picker_scaled_to_1080_lines() {
    let temp = tempfile::tempdir().unwrap();
    let scaled = temp.path().join("picker.png");
    image::open(fixture("relic-picker-3440x1440.png"))
        .unwrap()
        .resize_exact(2580, 1080, image::imageops::FilterType::Lanczos3)
        .save(&scaled)
        .unwrap();
    assert_reads(scaled, &["--picker"], PICKER);
}

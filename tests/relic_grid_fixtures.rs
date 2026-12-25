//! Regression test for the Void Relics grid scanner against real captured
//! frames (`tests/fixtures/ocr/`). This guards the calibration: a mis-set region
//! silently reads *zero* cards (the bug these fixtures were added to catch), so
//! the test asserts a healthy fraction of known relics still resolve.
//!
//! It drives the real `wf-lite relic-grid-file` command rather than reaching
//! into the binary's internals, and **self-skips** when the environment can't
//! run OCR — the binary was built with `--no-default-features` (dropping the
//! `ocr` feature, on by default since ADR-0017), or there's no cached relic
//! catalogue (a fresh CI box has neither) — so the suite stays green there.
//! Run it locally with a default `cargo test` and a populated
//! `~/.cache/warframe-lite/`.

use std::path::PathBuf;
use std::process::Command;

/// Relics the scanner should resolve from the reference frame. Deliberately a
/// subset of the visible cards, and the assertion only requires a majority: a
/// single frame reads one aligned scroll phase and OCR is fuzzy, so this guards
/// the calibration against the "zero cards" regression without being flaky about
/// exactly which cards a given run happens to catch.
const EXPECTED_NATIVE: &[&str] =
    &["Meso P13", "Meso V12", "Meso V15", "Neo D5", "Axi C6", "Axi G5", "Axi L6", "Axi N10"];

/// The same for a capture of the in-mission relic picker (2026-12-25, issue
/// #124), blacked out except for its cards and the rewards panel beside them.
const EXPECTED_PICKER: &[&str] =
    &["Neo M3", "Neo P1", "Neo R4", "Neo N13", "Neo T3", "Neo K5", "Neo E2", "Neo L2", "Neo Z6", "Neo B7", "Neo C6", "Neo B6"];

/// Whether this test binary was compiled with OCR (the `ocr` feature, on by
/// default per ADR-0017) at all — without it, `relic-grid-file` is the
/// `ocr_disabled.rs` stand-in (see `src/main.rs`'s `mod ocr;`) and can't
/// produce a real scan result. Pre-#71 this checked for a `tesseract` CLI
/// binary on `PATH`; ADR-0008 switched `wf-ocr` to in-process FFI linking
/// against `libtesseract`/`libleptonica`, so there's no CLI invocation (or
/// `WF_TESSERACT` override) to probe anymore — whether OCR exists in this
/// build is a compile-time fact.
fn ocr_available() -> bool {
    cfg!(feature = "ocr")
}

/// The scanner reads the relic catalogue from the disk cache; without it the
/// command would need the network, which a CI box doesn't have.
fn catalogue_cached() -> bool {
    wf_cache::cache_dir().map(|d| d.join(wf_relic::relics::CACHE_FILE).exists()).unwrap_or(false)
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ocr").join(name)
}

/// Scan `image` with `wf-lite relic-grid-file` and require most of `expected`.
fn assert_resolves(image: &str, flags: &[&str], expected: &[&str]) {
    if !ocr_available() || !catalogue_cached() {
        eprintln!("skipping: OCR not compiled in (built with --no-default-features) or cached catalogue unavailable");
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_wf-lite"))
        .arg("relic-grid-file")
        .arg(fixture(image))
        .args(flags)
        .output()
        .expect("run wf-lite relic-grid-file");
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Only the final observations, not the per-slot debug lines above them.
    let resolved = stdout.split("card observations:").nth(1).unwrap_or_default();

    let found = expected.iter().filter(|r| resolved.contains(**r)).count();
    assert!(
        found * 4 >= expected.len() * 3,
        "grid scanner resolved only {found}/{} expected relics — calibration regressed.\n{stdout}",
        expected.len()
    );
    assert!(!resolved.contains("UNOWNED"), "every relic in these captures is owned\n{resolved}");
}

#[test]
fn native_resolution_grid_resolves_most_known_relics() {
    assert_resolves("Screenshot_20260731_114749.png", &[], EXPECTED_NATIVE);
}

#[test]
fn picker_grid_resolves_most_known_relics() {
    assert_resolves("relic-picker-3440x1440.png", &["--picker"], EXPECTED_PICKER);
}

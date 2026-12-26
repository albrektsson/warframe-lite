//! `wf-lite`'s OCR commands, and the live overlay's relic auto-detection.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use wf_data::config::Config;
use wf_data::market::MarketClient;

mod relic_grid_watch;
mod relic_labels;
mod reward_watch;
mod scan_session;

use relic_grid_watch::{RelicGrid, RelicGridWatch, Scan};
use relic_labels::{RelicJudge, RelicLabels};
use reward_watch::{price_rewards, settle_rewards, PriceUpdate, RewardWatch, MIN_REWARDS};

use crate::catalogues::{live_mastery, load_mastery, load_vaulted, mastery_with, LiveMastery};
use crate::relics::{print_reward_table, reward_rows};
use crate::screen::SharedScreen;

/// Build the reward-screen candidate-centre geometry, applying any
/// `[overlay]` config overrides (see issue #6) on top of the built-in
/// calibration.
fn reward_regions(config: &Config) -> wf_relic::RewardRegions {
    let mut regions = wf_relic::RewardRegions::default_calibration();
    if let Some(pitch) = config.overlay.reward_pitch {
        regions.pitch = pitch;
    }
    if let Some(center_x) = config.overlay.reward_center_x {
        regions.center_x = center_x;
    }
    regions
}

/// Run the full reward pipeline on a saved PNG (calibration/validation):
/// OCR the candidate slots, show each slot's text, pick the real rewards, and
/// rank them. Usage: `wf-lite relic-file <path>`.
pub(crate) async fn relic_file(config: &Config) -> Result<()> {
    let path = std::env::args()
        .nth(2)
        .context("usage: relic-file <path-to-reward.png>")?;
    println!("\n== Relic file: {path} ==");
    let image = image::open(&path)
        .with_context(|| format!("opening {path}"))?
        .to_rgba8();

    let client = wf_data::http_client();
    let index =
        wf_relic::ItemIndex::load_cached(&client, &config.market_platform).await?;
    let regions = reward_regions(config);
    let ocr = wf_ocr::Ocr::new()?;

    let slots = ocr_regions(&image, &ocr, &regions);
    for (i, s) in slots.iter().enumerate() {
        let m = index.best_match(s);
        println!(
            "  slot {i}: {:<32} -> {}",
            format!("{:?}", s),
            m.map(|m| format!("{} ({:.0}%)", m.item.name, m.score * 100.0))
                .unwrap_or_else(|| "—".into())
        );
    }
    let names = wf_relic::select_rewards(&slots, &index);
    println!("  selected {} rewards: {names:?}", names.len());
    if names.len() < MIN_REWARDS {
        return Ok(());
    }

    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache();
    let vaulted = load_vaulted(&client, &index).await;
    let evals = wf_relic::evaluate_cached(
        &names,
        &index,
        &market,
        &cache,
        wf_relic::PriceOpts::default(),
        &vaulted,
    )
    .await;
    let mastery = load_mastery(config, &client).await;
    print_reward_table(&evals, &mastery);
    Ok(())
}

/// Normalized (mean-subtracted, unit-norm) grayscale of the bundled "unowned"
/// eye-icon template, plus its dimensions. Decoded once.
fn eye_template() -> &'static (Vec<f32>, usize, usize) {
    static T: std::sync::OnceLock<(Vec<f32>, usize, usize)> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let img = image::load_from_memory(include_bytes!("../assets/relic-unowned-eye.png"))
            .expect("bundled eye template decodes")
            .to_luma8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        let vals: Vec<f32> = img.pixels().map(|p| p[0] as f32).collect();
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        let centered: Vec<f32> = vals.iter().map(|v| v - mean).collect();
        let norm = centered.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        (centered.iter().map(|v| v / norm).collect(), w, h)
    })
}

/// Peak brightness-invariant (normalized cross-correlation) match of the "unowned"
/// eye template anywhere in the `eye` search window. NCC is contrast-invariant (a
/// card brightens on hover, but the eye persists) and the window tolerates
/// column-pitch drift. `1.0` = perfect match.
fn eye_ncc(image: &image::RgbaImage, eye: &wf_relic::Rect) -> f32 {
    let (tmpl, tw, th) = eye_template();
    let (rw, rh) = (eye.w as usize, eye.h as usize);
    if rw < *tw || rh < *th {
        return -1.0;
    }
    // Luma of the search window (clamped to the frame).
    let mut luma = vec![0f32; rw * rh];
    for y in 0..rh {
        for x in 0..rw {
            let px = image
                .get_pixel_checked(eye.x + x as u32, eye.y + y as u32)
                .map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
                .unwrap_or(0.0);
            luma[y * rw + x] = px;
        }
    }
    let mut best = -1.0f32;
    for oy in 0..=(rh - th) {
        for ox in 0..=(rw - tw) {
            let mut sum = 0.0;
            for ty in 0..*th {
                for tx in 0..*tw {
                    sum += luma[(oy + ty) * rw + ox + tx];
                }
            }
            let mean = sum / (tw * th) as f32;
            let (mut dot, mut nrm) = (0.0f32, 0.0f32);
            for ty in 0..*th {
                for tx in 0..*tw {
                    let pv = luma[(oy + ty) * rw + ox + tx] - mean;
                    dot += pv * tmpl[ty * tw + tx];
                    nrm += pv * pv;
                }
            }
            let ncc = if nrm > 1e-6 { dot / nrm.sqrt() } else { 0.0 };
            best = best.max(ncc);
        }
    }
    best
}

/// Threshold on [`eye_ncc`] above which a card is treated as unowned.
const EYE_THRESHOLD: f32 = 0.5;

/// Whether the "unowned" eye icon appears in `eye` (player does not own the relic).
fn card_has_eye(image: &image::RgbaImage, eye: &wf_relic::Rect) -> bool {
    eye_ncc(image, eye) >= EYE_THRESHOLD
}

/// Upper bound on a plausible per-refinement Intact owned count. Any badge that
/// reads above this is rejected as OCR garbage rather than trusted (see
/// ADR-0005). Deliberately well above a realistic hoard of one relic so genuine
/// large counts still register; the observed failure mode was a spurious "145"
/// for a real "15". Tunable — one of the two scan-calibration knobs.
const RELIC_COUNT_CAP: u32 = 99;

/// Max ink coverage for a name-crop to be treated as a text line rather than
/// relic-orb artwork. A name line is thin strokes on dark (well under this); an
/// orb or item render fills most of the crop. Lets the dense phase sampling skip
/// the many candidates that land on artwork without an OCR call.
const MAX_NAME_COVERAGE: f32 = 0.30;

/// Min horizontal ink spread (fraction of crop width) for a name crop to count
/// as a name *line* during phase alignment. A relic name spans most of the crop;
/// the `xN` count badge one row up is text too but only a narrow left strip, so
/// this stops phase selection from locking onto the badge row.
const MIN_NAME_HSPAN: f32 = 0.35;

/// One line of a relic's name (~20px at the reference height, plus slack) as a
/// fraction of its two-line crop. Most relics are Intact and need just the one.
const RELIC_NAME_LINE_HEIGHT: f32 = 24.0 / 84.0;

/// What a single frame concluded about one card — the relic and Inventory/
/// Sell scanners share this exact shape, so both use [`wf_ocr::gridscan::ObsKind`]
/// directly rather than each keeping their own copy.
use wf_ocr::gridscan::ObsKind;

use scan_session::{PartSession, RelicSession};

/// One relic card's resolved reading on a single frame.
type RelicObservation = ((String, wf_relic::Refinement), ObsKind);

/// Preprocessing for the relic grid: 4× upscale, light-on-dark threshold.
fn grid_pre() -> wf_ocr::Preprocess {
    wf_ocr::gridscan::default_grid_preprocess()
}

/// A relic card that was read, and where; and all of those in view.
type RelicCard = wf_ocr::gridscan::Card<(String, wf_relic::Refinement)>;
type RelicView = wf_ocr::gridscan::CardsInView<(String, wf_relic::Refinement)>;

/// How often to read the same cards before there's nothing more to learn: past
/// the most frames that any count needs to agree on.
const ENOUGH_READS: u32 = 12;

/// How often to read them before the log confirms that the picker is open: once
/// more in case of a miss. The rest of the reads can then still count.
const GUESS_READS: u32 = 2;

/// Fewer relics than this aren't taken for the picker on a guess.
const GUESS_MIN_CARDS: usize = 4;

/// How much longer to keep scanning while relics are in view.
const STILL_OPEN: std::time::Duration = std::time::Duration::from_secs(30);

fn relic_grid_regions(grid: RelicGrid) -> wf_relic::RelicGridRegions {
    match grid {
        RelicGrid::VoidRelics => wf_relic::RelicGridRegions::default_calibration(),
        RelicGrid::Picker => wf_relic::RelicGridRegions::picker_calibration(),
    }
}

/// OCR the relic grid in `image` and resolve each visible card to a
/// `(relic, refinement)` observation, via [`wf_ocr::gridscan::scan_grid`] — the
/// screen-agnostic phase-anchored scan/OCR-confirm loop shared with the
/// Inventory/Sell scanner (see ADR-0006). Reads *every* card — including ones
/// flagged with the "unowned" eye icon, whose name we still need so a later
/// scan can zero the right relic — at the single best-aligned vertical phase,
/// collapsing the frame to **one** vote per `(code, refinement)` so the
/// caller's agreement gate counts *frames*, not slots.
fn scan_relic_grid(
    image: &image::RgbaImage,
    ocr: &wf_ocr::Ocr,
    grid: RelicGrid,
    index: &wf_relic::RelicIndex,
) -> (Vec<RelicObservation>, Vec<RelicCard>) {
    let regions = relic_grid_regions(grid);
    let resolve = |raw: &str| -> Option<(String, wf_relic::Refinement)> {
        let (base, refinement) = wf_relic::parse_refinement(raw);
        let info = index.best_match(&base)?;
        Some((info.display.clone(), refinement))
    };
    let ownership_signal = |image: &image::RgbaImage, eye: &wf_ocr::gridscan::Rect| card_has_eye(image, eye);
    let cfg = wf_ocr::gridscan::GridConfig {
        pre: grid_pre(),
        max_name_coverage: MAX_NAME_COVERAGE,
        min_name_hspan: MIN_NAME_HSPAN,
        name_line_height: Some(RELIC_NAME_LINE_HEIGHT),
        badge_marker: Some('x'),
        badge_cap: RELIC_COUNT_CAP,
        resolve: &resolve,
        ownership_signal: Some(&ownership_signal),
    };
    let slots_for_phase = |w: u32, h: u32, phase: f32| -> Vec<wf_ocr::gridscan::Slot> {
        regions.slots(w, h, phase).into_iter().map(Into::into).collect()
    };

    let scan = wf_ocr::gridscan::scan_grid(image, ocr, slots_for_phase, &cfg);
    let observations = scan
        .observations
        .into_iter()
        // The mission moves behind the picker's see-through cards and can pass
        // for the eye (issue #124), so there it proves nothing, least of all
        // that the player owns none.
        .filter(|obs| grid != RelicGrid::Picker || obs.kind != ObsKind::Unowned)
        .map(|obs| (obs.key, obs.kind))
        .collect();
    (observations, scan.cards)
}

/// Upper bound on a plausible owned-count reading on the Inventory/Sell
/// screen. Meaningfully higher than the relic grid's cap: a real capture
/// showed `✓303` on a non-Prime item in the (out-of-scope) All tab, and even
/// scoped to the Prime Parts tab a common Blueprint/Systems/Chassis part can
/// pile up well past a relic's realistic hoard (see issue #37's
/// region-calibration research, resolving #32).
const INVENTORY_COUNT_CAP: u32 = 999;

/// One Inventory/Sell card's resolved reading on a single frame.
type InventoryObservation = (wf_relic::PrimePart, ObsKind);

/// OCR the Inventory/Sell screen's Prime Parts grid in `image` and resolve
/// each visible card to a [`wf_relic::PrimePart`] observation, via
/// [`wf_ocr::gridscan::scan_grid`] — the same screen-agnostic phase-anchored
/// scan/OCR-confirm loop [`scan_relic_grid`] uses. No ownership-signal icon:
/// this screen never lists a 0-owned card (see issue #37's
/// region-calibration research, resolving #32), so `ObsKind::Unowned` is
/// structurally possible but never produced here.
fn scan_inventory_grid(
    image: &image::RgbaImage,
    ocr: &wf_ocr::Ocr,
    regions: &wf_relic::InventoryGridRegions,
    quantities: &wf_relic::PartQuantities,
) -> Vec<InventoryObservation> {
    let resolve = |raw: &str| wf_relic::inventory_prime_part(raw, quantities);
    let cfg = wf_ocr::gridscan::GridConfig {
        pre: grid_pre(),
        max_name_coverage: MAX_NAME_COVERAGE,
        min_name_hspan: MIN_NAME_HSPAN,
        name_line_height: None,
        badge_marker: None,
        badge_cap: INVENTORY_COUNT_CAP,
        resolve: &resolve,
        ownership_signal: None,
    };
    let slots_for_phase = |w: u32, h: u32, phase: f32| -> Vec<wf_ocr::gridscan::Slot> {
        regions.slots(w, h, phase).into_iter().map(Into::into).collect()
    };

    wf_ocr::gridscan::scan_grid(image, ocr, slots_for_phase, &cfg)
        .observations
        .into_iter()
        .map(|obs| (obs.key, obs.kind))
        .collect()
}

/// Calibration: OCR the Inventory/Sell Prime Parts grid from a PNG and print
/// what resolved. `wf-lite inventory-grid-file <path-to-inventory.png>` — use
/// this against a real capture to correct [`wf_relic::InventoryGridRegions`]'s
/// currently-estimated absolute-position constants (see its doc comment).
pub(crate) async fn inventory_grid_file() -> Result<()> {
    let path = std::env::args()
        .nth(2)
        .context("usage: inventory-grid-file <path-to-inventory.png>")?;
    println!("\n== Inventory grid file: {path} ==");
    let image = image::open(&path).with_context(|| format!("opening {path}"))?.to_rgba8();
    let client = wf_data::http_client();
    let quantities = wf_relic::PartQuantities::load_cached(&client).await?;
    let ocr = wf_ocr::Ocr::new()?;
    let regions = wf_relic::InventoryGridRegions::default_calibration();

    let found = scan_inventory_grid(&image, &ocr, &regions, &quantities);
    println!("  resolved {} card observations:", found.len());
    for o in &found {
        let what = match o.1 {
            ObsKind::Count(n) => format!("x{n}"),
            ObsKind::Abstain => "badge unreadable (abstain)".to_string(),
            ObsKind::Unowned => "UNOWNED (unexpected on this screen)".to_string(),
        };
        println!("    {} {} {what}", o.0.prime, o.0.part);
    }
    Ok(())
}

/// Calibration: OCR the Void Relics grid from a PNG and print what resolved.
/// `wf-lite relic-grid-file <path-to-relics.png> [--picker]`, with `--picker`
/// for a capture of the in-mission relic picker.
pub(crate) async fn relic_grid_file() -> Result<()> {
    let path = std::env::args()
        .nth(2)
        .context("usage: relic-grid-file <path-to-relics.png> [--picker]")?;
    let grid = if std::env::args().any(|a| a == "--picker") { RelicGrid::Picker } else { RelicGrid::VoidRelics };
    println!("\n== Relic grid file: {path} ==");
    let image = image::open(&path)
        .with_context(|| format!("opening {path}"))?
        .to_rgba8();
    let client = wf_data::http_client();
    let index = wf_relic::RelicIndex::load_cached(&client).await?;
    let ocr = wf_ocr::Ocr::new()?;
    let regions = relic_grid_regions(grid);

    // Per-slot debug (eye NCC + OCR) to calibrate ownership + regions, at the
    // same best-aligned phase the live scanner picks.
    let pre = grid_pre();
    let resolve = |raw: &str| -> Option<(String, wf_relic::Refinement)> {
        let (base, refinement) = wf_relic::parse_refinement(raw);
        let info = index.best_match(&base)?;
        Some((info.display.clone(), refinement))
    };
    let ownership_signal = |image: &image::RgbaImage, eye: &wf_ocr::gridscan::Rect| card_has_eye(image, eye);
    let cfg = wf_ocr::gridscan::GridConfig {
        pre,
        max_name_coverage: MAX_NAME_COVERAGE,
        min_name_hspan: MIN_NAME_HSPAN,
        name_line_height: Some(RELIC_NAME_LINE_HEIGHT),
        badge_marker: Some('x'),
        badge_cap: RELIC_COUNT_CAP,
        resolve: &resolve,
        ownership_signal: Some(&ownership_signal),
    };
    let slots_for_phase = |w: u32, h: u32, phase: f32| -> Vec<wf_ocr::gridscan::Slot> {
        regions.slots(w, h, phase).into_iter().map(Into::into).collect()
    };
    let phase = wf_ocr::gridscan::best_phase(&image, slots_for_phase, &cfg);
    for (i, slot) in regions.slots(image.width(), image.height(), phase).iter().enumerate() {
        let ncc = eye_ncc(&image, &slot.eye);
        let crop = wf_ocr::gridscan::crop_rect(&image, &slot.name);
        let raw = ocr.recognize(&crop, pre, wf_ocr::PageMode::Block).unwrap_or_default().replace('\n', " ");
        let (matched, refinement) = match wf_ocr::gridscan::read_name(&crop, &ocr, &cfg) {
            Some((code, refinement)) => (code, refinement),
            None => ("—".to_string(), wf_relic::Refinement::Intact),
        };
        let badge = slot
            .count
            .map_or(ObsKind::Abstain, |badge| wf_ocr::gridscan::read_badge(&image, &badge, &ocr, &cfg));
        println!(
            "  slot {i:2}: eye={ncc:+.2} {} ocr={raw:?} -> {} [{refinement:?}] {}",
            if ncc >= EYE_THRESHOLD { "UNOWNED" } else { "owned  " },
            matched,
            match badge {
                ObsKind::Count(n) => format!("x{n}"),
                ObsKind::Abstain => "badge?".to_string(),
                ObsKind::Unowned => "-".to_string(),
            }
        );
    }

    let (found, _) = scan_relic_grid(&image, &ocr, grid, &index);
    println!("  resolved {} card observations:", found.len());
    for o in &found {
        let what = match o.1 {
            ObsKind::Count(n) => format!("x{n}"),
            ObsKind::Abstain => "badge unreadable (abstain)".to_string(),
            ObsKind::Unowned => "UNOWNED (eye)".to_string(),
        };
        println!("    {:<16} [{:?}] {what}", o.0.0, o.0.1);
    }
    Ok(())
}

/// Capture the live reward screen, OCR the candidate slots, pick the real
/// rewards (handles 2–4 centred cards + wrapped names), and rank by plat/ducats.
pub(crate) async fn relic_scan(config: &Config) -> Result<()> {
    println!("\n== Relic scan ==");
    let cap = crate::capture::capture_warframe(None)?;
    println!("  captured {}x{}", cap.image.width(), cap.image.height());

    let client = wf_data::http_client();
    let index =
        wf_relic::ItemIndex::load_cached(&client, &config.market_platform).await?;
    let regions = reward_regions(config);
    let ocr = wf_ocr::Ocr::new()?;

    let slots = ocr_regions(&cap.image, &ocr, &regions);
    let names = wf_relic::select_rewards(&slots, &index);
    if names.len() < MIN_REWARDS {
        println!(
            "  only {} reward name(s) resolved — likely not on the Void Fissure reward screen",
            names.len()
        );
        return Ok(());
    }

    let market = MarketClient::new(client.clone(), config.market_platform.clone());
    let cache = wf_relic::price_cache();
    let vaulted = load_vaulted(&client, &index).await;
    let evals = wf_relic::evaluate_cached(
        &names,
        &index,
        &market,
        &cache,
        wf_relic::PriceOpts::default(),
        &vaulted,
    )
    .await;
    let mastery = load_mastery(config, &client).await;
    print_reward_table(&evals, &mastery);
    Ok(())
}

/// OCR a region of a saved PNG using the real `wf-ocr` pipeline — used to
/// calibrate reward-name crop coordinates and preprocessing against a captured
/// reward screen. Threshold/scale tunable via `WF_OCR_THRESHOLD` / `WF_OCR_SCALE`.
/// Usage: `wf-lite ocr-file <path> <x> <y> <w> <h>`; saves `<path>.pre.png`.
pub(crate) fn ocr_file() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(2).collect();
    anyhow::ensure!(a.len() == 5, "usage: ocr-file <path> <x> <y> <w> <h>");
    let (path, x, y, w, h): (String, u32, u32, u32, u32) = (
        a[0].clone(),
        a[1].parse().context("x")?,
        a[2].parse().context("y")?,
        a[3].parse().context("w")?,
        a[4].parse().context("h")?,
    );

    let threshold: u8 = std::env::var("WF_OCR_THRESHOLD").ok().and_then(|v| v.parse().ok()).unwrap_or(140);
    let scale: u32 = std::env::var("WF_OCR_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let pre = wf_ocr::Preprocess { scale, threshold, light_text: true };

    let img = image::open(&path).with_context(|| format!("opening {path}"))?.to_rgba8();
    let crop = image::imageops::crop_imm(&img, x, y, w, h).to_image();
    wf_ocr::preprocess(&crop, pre)
        .save(format!("{path}.pre.png"))
        .ok();

    let ocr = wf_ocr::Ocr::new()?;
    let text = ocr.recognize(&crop, pre, wf_ocr::PageMode::Line)?;
    println!("region ({x},{y},{w},{h}) thr={threshold} scale={scale}: '{text}'");
    Ok(())
}

/// Capture the Warframe window (or a sub-region `x y w h`) and OCR it — an
/// end-to-end test of the capture → preprocess → tesseract pipeline.
pub(crate) fn ocr_test() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(2).collect();
    let region = if a.len() == 4 {
        Some(crate::capture::Region {
            x: a[0].parse().context("x")?,
            y: a[1].parse().context("y")?,
            width: a[2].parse().context("w")?,
            height: a[3].parse().context("h")?,
        })
    } else {
        None
    };

    println!("\n== OCR test ==");
    let cap = crate::capture::capture_warframe(region)?;
    println!("  captured {}x{}", cap.image.width(), cap.image.height());

    let ocr = wf_ocr::Ocr::new()?;
    let text = ocr.recognize(&cap.image, wf_ocr::Preprocess::default(), wf_ocr::PageMode::Block)?;
    println!("  --- recognized text ---\n{}\n  --- end ---", text);
    Ok(())
}

/// Deadline the owned-relic scan should keep running until, shared between
/// `relic_watch_loop` (which extends it from `EE.log`) and `relic_scan_loop`
/// (which reads it every iteration to decide whether to scan or idle).
type RelicDeadline = Arc<Mutex<Option<std::time::Instant>>>;

/// How `relic_watch_loop` steers `relic_scan_loop`.
#[derive(Clone, Default)]
struct RelicScanControl {
    deadline: RelicDeadline,
    /// The grid to expect on screen, read for every frame.
    grid: Arc<Mutex<ExpectedGrid>>,
}

#[derive(Clone, Copy, Default)]
struct ExpectedGrid {
    grid: RelicGrid,
    /// The log said that it's open, rather than that it should be by now.
    confirmed: bool,
}

impl RelicScanControl {
    fn apply(&self, scan: Scan) {
        tracing::debug!("relic scan: {scan:?}");
        let (deadline, grid) = match scan {
            Scan::Until(until, grid) => (Some(until), Some(ExpectedGrid { grid, confirmed: true })),
            Scan::ExpectPicker(until) => {
                (Some(until), Some(ExpectedGrid { grid: RelicGrid::Picker, confirmed: false }))
            }
            Scan::Stop => (None, None),
        };
        // Before the deadline, so a scan never starts with the old one.
        if let Some(grid) = grid {
            *self.grid.lock().unwrap() = grid;
        }
        *self.deadline.lock().unwrap() = deadline;
    }
}

/// Deadline the owned-Prime-Part scan should keep running until — the
/// Inventory/Sell screen's counterpart to [`RelicDeadline`], extended by
/// whatever detects the Inventory/Sell screen opening and read every
/// iteration by [`inventory_scan_loop`].
type InventoryDeadline = Arc<Mutex<Option<std::time::Instant>>>;

/// Shared handles the renderer loop needs to background-warm the price cache
/// when a relic tier the player owns becomes crackable (see
/// [`prewarm_new_tiers`]) — the four pieces of the "Relic auto-detection"
/// block's state that pricing actually needs, `None` (via the caller's
/// `Option<PrewarmCtx>`) when that block couldn't load the relic catalogue.
#[derive(Clone)]
pub(crate) struct PrewarmCtx {
    market: MarketClient,
    cache: Arc<wf_relic::PriceCache>,
    relic_index: Arc<wf_relic::RelicIndex>,
    item_index: Arc<wf_relic::ItemIndex>,
}

/// Bring up relic auto-detection (reward-screen watch + owned-relic/
/// Prime-Part grid scans) if OCR, an EE.log, and the item catalogue are all
/// available.
/// Returns the shared pricing context the renderer loop uses for
/// fissure-start price pre-warming, or `None` if any prerequisite is missing
/// (auto-detect stays off; the rest of the overlay runs normally).
pub(crate) async fn start_relic_watch(
    config: &Config,
    client: &reqwest::Client,
    screen: SharedScreen,
) -> Option<PrewarmCtx> {
    let ocr = match wf_ocr::Ocr::new() {
        Ok(ocr) => Arc::new(ocr),
        Err(e) => {
            println!("  relic auto-detect: OFF ({e})");
            return None;
        }
    };
    let ee_log = match config.resolve_ee_log() {
        Ok(ee_log) => ee_log,
        Err(e) => {
            println!("  relic auto-detect: OFF (no EE.log: {e:#})");
            return None;
        }
    };
    let index = match wf_relic::ItemIndex::load_cached(client, &config.market_platform).await {
        Ok(index) => Arc::new(index),
        Err(e) => {
            println!("  relic auto-detect: OFF (item catalogue load failed: {e:#})");
            return None;
        }
    };
    let cache = Arc::new(wf_relic::price_cache());
    // Relic drop tables, for the owned-relic scan, vaulted badges and price
    // pre-warming; the reward screen is read without them.
    let relic_index = wf_relic::RelicIndex::load_cached(client)
        .await
        .inspect_err(|e| tracing::warn!("relic drop tables unavailable; owned-relic scanning is off: {e:#}"))
        .ok()
        .map(Arc::new);
    // Computed once here since it's a pure join over already-cached catalogues,
    // not something to redo on every reward-screen detection.
    let vaulted = relic_index.as_ref().map(|ri| wf_relic::vaulted_rewards(ri, &index)).unwrap_or_default();
    // Prime Part build quantities, doubling as the Inventory/Sell scanner's
    // catalog-matching authority (see `wf_relic::inventory_prime_part`).
    let part_quantities = wf_relic::PartQuantities::load_cached(client)
        .await
        .inspect_err(|e| tracing::warn!("Prime Part catalogue unavailable; owned-part scanning is off: {e:#}"))
        .ok()
        .map(Arc::new);
    let quantities = part_quantities.clone().unwrap_or_else(|| Arc::new(wf_relic::PartQuantities::empty()));
    let mastery = mastery_with(config, client, &quantities).await;
    println!(
        "  relic auto-detect: ON ({} items; {} relics; {} cached prices; {}; watching {})",
        index.len(),
        relic_index.as_ref().map_or(0, |r| r.len()),
        cache.len(),
        mastery.summary(),
        ee_log.display()
    );
    let market = MarketClient::new(client.clone(), config.market_platform.clone());

    let mastery = live_mastery(config, client.clone(), quantities.clone(), mastery);

    // Background price pre-warm (see `prewarm_new_tiers` and `run_overlay`'s
    // renderer loop): needs a relic's reward pool.
    let prewarm_ctx = relic_index.clone().map(|relic_index| PrewarmCtx {
        market: market.clone(),
        cache: cache.clone(),
        relic_index,
        item_index: index.clone(),
    });

    // The owned-relic scan runs in its own tightly-looped task (see
    // relic_scan_loop) so it isn't throttled by relic_watch_loop's
    // POLL_INTERVAL or by how long a scan itself takes — the Relics list
    // scrolls continuously, so sampling as fast as possible is what actually
    // catches it, not waiting out a fixed interval.
    let relic_scan = relic_index.map(|relic_index| {
        let control = RelicScanControl::default();
        let judge = RelicJudge::new(mastery.clone(), quantities, &index);
        tokio::spawn(relic_scan_loop(
            control.clone(),
            ocr.clone(),
            relic_index.clone(),
            RelicLabels::new(relic_index, index.clone(), market.clone(), cache.clone(), screen.clone(), judge),
            screen.clone(),
            wf_relic::OwnedInventory::open(),
        ));
        control
    });

    // The owned-Prime-Part scan mirrors it: its own task, armed by an EE.log
    // event via `relic_watch_loop`.
    let inventory_deadline = part_quantities.map(|quantities| {
        let deadline: InventoryDeadline = Arc::new(Mutex::new(None));
        tokio::spawn(inventory_scan_loop(
            deadline.clone(),
            ocr.clone(),
            quantities,
            wf_relic::InventoryGridRegions::default_calibration(),
            wf_relic::OwnedInventory::open(),
        ));
        deadline
    });

    let rewards = RewardScanner { ocr, regions: reward_regions(config), index, market, cache, mastery, vaulted };
    tokio::spawn(relic_watch_loop(ee_log, rewards, screen, relic_scan, inventory_deadline));

    prewarm_ctx
}

/// [`wf_relic::PriceOpts::fetch_timeout`] used for pre-warming, well past
/// [`wf_relic::PriceOpts::default`]'s 2.5s — that default is tuned for the
/// ~15s reward-screen selection window, but a pre-warm runs minutes ahead of
/// it with no such deadline, so a slow warframe.market response should get a
/// real chance to land here instead of timing out and leaving the item to
/// warm cold later anyway.
const PREWARM_FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Load the current owned-relic set from disk and warm the price cache for
/// every tradable reward of an owned relic whose tier is in `tiers` (see
/// [`wf_relic::active_tier_reward_names`]) — the actual pre-warm work behind
/// the renderer loop's newly-active-tier dispatch. Spawned as its own
/// detached task each time new tiers appear, so a slow warframe.market
/// response never delays the next rendered frame.
pub(crate) async fn prewarm_new_tiers(ctx: PrewarmCtx, tiers: std::collections::HashSet<String>) {
    let owned = wf_relic::OwnedInventory::open().relics().map(|s| s.value).unwrap_or_default();
    let evidence = wf_relic::owned_evidence(&owned);
    let names = wf_relic::active_tier_reward_names(&evidence, &ctx.relic_index, &tiers);
    if names.is_empty() {
        return;
    }
    tracing::info!(
        "fissure pre-warm: tier(s) {} active — warming {} reward price(s)",
        tiers.iter().cloned().collect::<Vec<_>>().join(", "),
        names.len()
    );
    let opts = wf_relic::PriceOpts { fetch_timeout: PREWARM_FETCH_TIMEOUT, ..wf_relic::PriceOpts::default() };
    wf_relic::prewarm_reward_prices(&names, &ctx.item_index, &ctx.market, &ctx.cache, opts).await;
}

/// How long an `Event::InventorySellOpen` keeps [`inventory_scan_loop`]
/// scanning.
const INVENTORY_SCAN_WINDOW: std::time::Duration = std::time::Duration::from_secs(180);

/// Watch the EE.log for a relic **crack** / reward-screen line, which opens a
/// poll window scanned until the 4-choice screen resolves (publishing the
/// ranked reward to `screen`). A relic grid opening or closing instead steers
/// `relic_scan` (see [`RelicGridWatch`]), and an
/// **Inventory/Sell** open (`InventorySellOpen`) extends `inventory_deadline`
/// the same way — the actual owned-relic/owned-Prime-Part scanning happens in
/// their own separate, tightly-looped tasks ([`relic_scan_loop`],
/// [`inventory_scan_loop`]), so a slow or expensive scan never throttles
/// reward-screen detection (and vice versa: reward-screen debounce logic
/// never throttles either scan).
async fn relic_watch_loop(
    ee_log: std::path::PathBuf,
    rewards: RewardScanner,
    screen: SharedScreen,
    relic_scan: Option<RelicScanControl>,
    inventory_deadline: Option<InventoryDeadline>,
) {
    use std::time::{Duration, Instant};
    use crate::ee_log::Event;

    // Bounds how quickly a line in the log or an expected screen is acted on.
    // Cheap when the log hasn't grown; `watch` paces the looks at the screen.
    const POLL_INTERVAL: Duration = Duration::from_millis(100);

    let mut tailer = crate::ee_log::LogTailer::from_end(&ee_log);
    let rewards = Arc::new(rewards);
    let mut watch = RewardWatch::default();
    let mut relic_grid = RelicGridWatch::default();
    let mut clock = crate::ee_log::LogClock::default();

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        for line in tailer.poll().unwrap_or_default() {
            let Some(line) = crate::ee_log::parse_line(&line) else { continue };
            let written = clock.written(line.secs, Instant::now());
            let Some(event) = crate::ee_log::classify(&line) else { continue };
            if let (Some(control), Some(scan)) = (&relic_scan, relic_grid.event(&event, written)) {
                control.apply(scan);
            }
            if event == Event::RelicRoundOver {
                watch.round_over(written);
            }
            match event {
                Event::RelicCrack | Event::RelicRewardScreen | Event::RelicRewardsIn | Event::RelicRoundOver => {
                    if watch.relic_activity(Instant::now()) {
                        tracing::info!("relic activity — watching for the reward screen");
                    }
                }
                Event::InventorySellOpen => {
                    if let Some(d) = &inventory_deadline {
                        *d.lock().unwrap() = Some(Instant::now() + INVENTORY_SCAN_WINDOW);
                    }
                }
                _ => {}
            }
        }

        if let (Some(control), Some(scan)) = (&relic_scan, relic_grid.due(Instant::now())) {
            control.apply(scan);
        }

        if !watch.should_look(Instant::now()) {
            continue;
        }
        watch.looked(Instant::now());
        let Some(names) = rewards.read().await.filter(|names| names.len() >= MIN_REWARDS) else {
            continue; // screen not up yet (or already gone) — keep polling
        };
        let seen = Instant::now();
        watch.shown(seen);
        let (rewards, screen) = (rewards.clone(), screen.clone());
        tokio::spawn(async move {
            rewards.present(names, seen, screen).await;
        });
    }
}

/// Reads the reward screen and turns what it says into overlay rows.
struct RewardScanner {
    ocr: Arc<wf_ocr::Ocr>,
    regions: wf_relic::RewardRegions,
    index: Arc<wf_relic::ItemIndex>,
    market: MarketClient,
    cache: Arc<wf_relic::PriceCache>,
    mastery: LiveMastery,
    vaulted: HashMap<String, bool>,
}

impl RewardScanner {
    /// The reward names on screen right now, or `None` if it can't be captured.
    async fn read(&self) -> Option<Vec<String>> {
        let (ocr, regions, index) = (self.ocr.clone(), self.regions.clone(), self.index.clone());
        match tokio::task::spawn_blocking(move || capture_rewards(&ocr, &regions, &index)).await {
            Ok(Ok(names)) => Some(names),
            Ok(Err(e)) => {
                tracing::warn!("reward capture failed: {e:#}");
                None
            }
            Err(e) => {
                tracing::warn!("scan task join error: {e}");
                None
            }
        }
    }

    async fn present(&self, names: Vec<String>, seen: std::time::Instant, screen: SharedScreen) {
        let owned = wf_relic::OwnedInventory::open().parts();
        let wishlist = wf_relic::wishlist::load();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let settle = settle_rewards(names, || self.read(), move |names| {
            let _ = tx.send(names);
        });
        let mut best = None;
        let price = price_rewards(
            rx,
            |name| wf_relic::evaluate_known_reward(name, &self.index, &self.cache, &self.vaulted),
            |slug| self.price_request(slug),
            |evals| {
                let rows = reward_rows(evals, &self.mastery.borrow(), &owned, &wishlist);
                best = rows.iter().find(|row| row.best_pick).map(|row| row.name.clone());
                screen.show_reward(seen, rows);
            },
        );
        let ((), changed) = tokio::join!(settle, price);
        if let Some(best) = best {
            tracing::info!("reward screen captured — best pick = {best}");
        }
        if changed {
            let cache = self.cache.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || cache.save()).await {
                tracing::warn!("reward cache save task failed: {e}");
            }
        }
    }

    fn price_request(
        &self,
        slug: String,
    ) -> Option<impl std::future::Future<Output = Option<PriceUpdate>>> {
        let opts = wf_relic::PriceOpts::default();
        if self.cache.get(&slug).is_some_and(|price| price.age() < opts.fresh_ttl) {
            return None;
        }
        let (cache, market) = (self.cache.clone(), self.market.clone());
        Some(async move {
            let (plat, status) = wf_relic::cached_plat_status(&cache, &market, &slug, opts).await;
            (status == wf_relic::FetchStatus::Ok).then_some(PriceUpdate { slug, plat })
        })
    }
}

/// Scan the owned-relic grid on its own tight cadence, independent of
/// `relic_watch_loop`'s fixed `POLL_INTERVAL`.
///
/// The Relics list scrolls **continuously** (not snapped to row boundaries), so
/// any single frame's fixed grid positions only line up with the real card
/// text some of the time (see [`wf_relic::RelicGridRegions::row_phases`] for the
/// per-frame half of the fix). The other half is here: sampling as fast as the
/// hardware allows — rather than waiting out a fixed poll interval on top of
/// however long a scan itself takes — is what actually catches more of the
/// list quickly, since each additional sample is another chance to catch cards
/// at a favorable scroll offset.
/// [`wf_ocr::gridscan::ScanLoopBody`] for the Void Relics screen: on top of the
/// shared deadline/idle/cadence skeleton, tracks per-session tally/identity
/// bookkeeping and the overlay's scan-progress indicator (see ADR-0009's
/// Seen tier for why relic tracking needs `identity_reads`/`session_seen_count`
/// where the simpler Inventory/Sell scanner does not).
struct RelicScanBody {
    ocr: Arc<wf_ocr::Ocr>,
    relic_index: Arc<wf_relic::RelicIndex>,
    control: RelicScanControl,
    labels: RelicLabels,
    /// The cards on screen now, as far as they've been read.
    view: Option<RelicView>,
    /// When the scan last learned something, for its progress panel.
    last_news: std::time::Instant,
    screen: SharedScreen,
    // Only this visit's votes are held here, never the owned set itself: it
    // lives on disk, where a mem-scan can rewrite it while the overlay runs.
    inventory: wf_relic::OwnedInventory,
    session: RelicSession,
    /// Whether this scan's start was announced: not while it's only a guess.
    announced: bool,
}

impl RelicScanBody {
    fn announce(&mut self, grid: RelicGrid) {
        self.announced = true;
        self.last_news = std::time::Instant::now();
        // Show scanning has started before the first capture even completes,
        // rather than nothing until a relic clears its trust bar.
        self.screen.lock().set_scan(Some(wf_overlay::ScanProgress::default()));
        tracing::info!(
            "relic grid opened ({:?}) — scanning as you scroll ({} relics known from before)",
            grid,
            self.inventory.relics().map_or(0, |s| s.value.len())
        );
    }
}

impl wf_ocr::gridscan::ScanLoopBody for RelicScanBody {
    fn activate(&mut self) {
        self.session = RelicSession::new();
        self.announced = false;
    }

    fn deactivate(&mut self) {
        self.screen.lock().set_scan(None);
        self.view = None;
        self.labels.close();
    }

    async fn tick(&mut self) -> bool {
        let ExpectedGrid { grid, confirmed } = *self.control.grid.lock().unwrap();
        if confirmed && !self.announced {
            self.announce(grid);
        }

        // First, and quickly: are the labels still on the right cards?
        let view = self.view.take();
        let looked = tokio::task::spawn_blocking(move || {
            let t0 = std::time::Instant::now();
            let cap = crate::capture::capture_warframe(None)?;
            let view = view.filter(|v| v.still_in(&cap.image));
            tracing::debug!("relic scan: captured and compared in {:?}", t0.elapsed());
            Ok::<_, anyhow::Error>((cap, view))
        })
        .await;
        let (cap, view) = match looked {
            Ok(Ok(looked)) => looked,
            failed => {
                if let Ok(Err(e)) = failed {
                    tracing::debug!("relic scan: no picture of the game: {e:#}");
                }
                self.labels.hide();
                return false;
            }
        };
        match &view {
            Some(view) => {
                let window = (cap.root_x.into(), cap.root_y.into());
                self.labels.show(&view.cards().collect::<Vec<_>>(), window, grid == RelicGrid::Picker);
                self.keep_scanning(grid);
            }
            None => self.labels.hide(),
        }
        if self.last_news.elapsed() > wf_ocr::gridscan::ScanCadence::default().idle {
            self.screen.lock().set_scan(None);
        }
        let enough = if confirmed { ENOUGH_READS } else { GUESS_READS };
        if view.as_ref().is_some_and(|v| v.reads() >= enough) {
            self.view = view;
            return true;
        }

        let still = view.is_some();
        let (ocr2, ridx2) = (self.ocr.clone(), self.relic_index.clone());
        let scanned = tokio::task::spawn_blocking(move || {
            let t0 = std::time::Instant::now();
            let (found, cards) = scan_relic_grid(&cap.image, &ocr2, grid, &ridx2);
            tracing::debug!("relic scan: read {} cards in {:?}", cards.len(), t0.elapsed());
            let view = match view {
                Some(mut view) => view.read_again(&cap.image, cards).then_some(view),
                None if !confirmed && cards.len() < GUESS_MIN_CARDS => None,
                None => RelicView::new(&cap.image, cards),
            };
            (found, view)
        })
        .await;
        let Ok((found, view)) = scanned else {
            return false;
        };
        self.view = view;
        // Only a screen the log vouches for says what the player owns.
        if !confirmed {
            return self.view.is_some();
        }

        let mut owned_len = 0;
        let changed = self
            .inventory
            .update_relics(|owned| {
                let changed = self.session.observe(owned, &found, still);
                owned_len = owned.len();
                changed
            })
            .unwrap_or_else(|e| {
                tracing::warn!("relic scan not saved: {e:#}");
                self.session.save_failed();
                false
            });
        if changed {
            self.last_news = std::time::Instant::now();
            self.screen.lock().set_scan(Some(wf_overlay::ScanProgress {
                seen: self.session.seen(),
                confirmed: self.session.confirmed(),
            }));
            tracing::info!("relic scan: {owned_len} relics owned");
        }
        // Relics in view need their labels kept in place, news or not.
        changed || self.view.is_some()
    }
}

impl RelicScanBody {
    /// The Void Relics screen is still up: don't let the scan run out. (The
    /// picker's ends with its countdown, and the log says when.)
    fn keep_scanning(&self, grid: RelicGrid) {
        if grid == RelicGrid::VoidRelics {
            if let Some(until) = self.control.deadline.lock().unwrap().as_mut() {
                *until = (*until).max(std::time::Instant::now() + STILL_OPEN);
            }
        }
    }
}

async fn relic_scan_loop(
    control: RelicScanControl,
    ocr: Arc<wf_ocr::Ocr>,
    relic_index: Arc<wf_relic::RelicIndex>,
    labels: RelicLabels,
    screen: SharedScreen,
    inventory: wf_relic::OwnedInventory,
) {
    let body = RelicScanBody {
        ocr,
        relic_index,
        control: control.clone(),
        labels,
        view: None,
        last_news: std::time::Instant::now(),
        screen,
        inventory,
        session: RelicSession::new(),
        announced: false,
    };
    wf_ocr::gridscan::run_scan_loop(control.deadline, wf_ocr::gridscan::ScanCadence::default(), body).await;
}

/// [`wf_ocr::gridscan::ScanLoopBody`] for the Inventory/Sell screen's Prime Parts
/// grid.
struct InventoryScanBody {
    ocr: Arc<wf_ocr::Ocr>,
    quantities: Arc<wf_relic::PartQuantities>,
    inventory_regions: wf_relic::InventoryGridRegions,
    inventory: wf_relic::OwnedInventory,
    session: PartSession,
}

impl wf_ocr::gridscan::ScanLoopBody for InventoryScanBody {
    fn activate(&mut self) {
        self.session = PartSession::new();
        tracing::info!(
            "inventory/sell screen opened — scanning as you scroll ({} parts known from before)",
            self.inventory.parts().iter().count()
        );
    }

    async fn tick(&mut self) -> bool {
        let (ocr2, regions2, quantities2) =
            (self.ocr.clone(), self.inventory_regions.clone(), self.quantities.clone());
        let scanned = tokio::task::spawn_blocking(move || {
            let t0 = std::time::Instant::now();
            let cap = crate::capture::capture_warframe(None)?;
            let captured = t0.elapsed();
            let found = scan_inventory_grid(&cap.image, &ocr2, &regions2, &quantities2);
            tracing::debug!(
                "inventory scan cycle: capture {captured:?}, scan {:?}",
                t0.elapsed() - captured
            );
            Ok::<_, anyhow::Error>(found)
        })
        .await;
        let Ok(Ok(found)) = scanned else {
            return false;
        };

        let mut owned_len = 0;
        let changed = self
            .inventory
            .update_parts(|owned| {
                let changed = self.session.observe(owned, &found);
                owned_len = owned.values().map(|m| m.len()).sum::<usize>();
                changed
            })
            .unwrap_or_else(|e| {
                tracing::warn!("inventory scan not saved: {e:#}");
                self.session.save_failed();
                false
            });
        if changed {
            tracing::info!("inventory scan: {owned_len} parts owned");
        }
        changed
    }
}

/// Scan the Inventory/Sell screen's Prime Parts grid on its own tight
/// cadence, mirroring [`relic_scan_loop`] — same continuous-scroll,
/// phase-anchored sampling rationale (see [`wf_relic::InventoryGridRegions`]),
/// same disk-persisted cumulative owned set (see [`InventoryScanBody`]).
async fn inventory_scan_loop(
    inventory_deadline: InventoryDeadline,
    ocr: Arc<wf_ocr::Ocr>,
    quantities: Arc<wf_relic::PartQuantities>,
    inventory_regions: wf_relic::InventoryGridRegions,
    inventory: wf_relic::OwnedInventory,
) {
    let session = PartSession::new();
    let body = InventoryScanBody { ocr, quantities, inventory_regions, inventory, session };
    wf_ocr::gridscan::run_scan_loop(inventory_deadline, wf_ocr::gridscan::ScanCadence::default(), body).await;
}

/// OCR each candidate reward-name slot of an already-captured frame. Slots are
/// read as two-line blocks (long reward names wrap). Returns one string per
/// candidate slot; callers use [`wf_relic::select_rewards`] to keep the real
/// rewards.
fn ocr_regions(
    image: &image::RgbaImage,
    ocr: &wf_ocr::Ocr,
    regions: &wf_relic::RewardRegions,
) -> Vec<String> {
    ocr_slots(image, ocr, &regions.candidate_slots(image.width(), image.height()))
}

fn ocr_slots(image: &image::RgbaImage, ocr: &wf_ocr::Ocr, slots: &[wf_relic::Rect]) -> Vec<String> {
    let read = |r: &wf_relic::Rect| {
        let crop = image::imageops::crop_imm(image, r.x, r.y, r.w, r.h).to_image();
        ocr.recognize(&crop, wf_ocr::Preprocess::default(), wf_ocr::PageMode::Block)
            .unwrap_or_default()
            .replace('\n', " ")
    };
    std::thread::scope(|scope| {
        let reads: Vec<_> = slots.iter().map(|slot| scope.spawn(move || read(slot))).collect();
        reads.into_iter().map(|r| r.join().unwrap_or_default()).collect()
    })
}

/// The candidate slots around the middle. Whether there are 2, 3 or 4 rewards,
/// at least one of them is in these.
const MIDDLE: std::ops::Range<usize> = 2..5;

/// Blocking: capture the Warframe window and read the rewards on it. This runs
/// over and over during a mission, so it reads the rest of the screen only if
/// there is a reward in the middle.
fn capture_rewards(
    ocr: &wf_ocr::Ocr,
    regions: &wf_relic::RewardRegions,
    index: &wf_relic::ItemIndex,
) -> Result<Vec<String>> {
    let image = crate::capture::capture_warframe(None)?.image;
    let slots = regions.candidate_slots(image.width(), image.height());
    let middle = ocr_slots(&image, ocr, &slots[MIDDLE]);
    if wf_relic::select_rewards(&middle, index).is_empty() {
        return Ok(Vec::new());
    }
    let outer = ocr_slots(&image, ocr, &[&slots[..MIDDLE.start], &slots[MIDDLE.end..]].concat());
    let (left, right) = outer.split_at(MIDDLE.start);
    Ok(wf_relic::select_rewards(&[left, &middle, right].concat(), index))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every card the picker fixture shows, with its badge read as it is and
    /// again after `change`.
    fn badges(change: impl Fn(u8) -> u8) -> Vec<(ObsKind, ObsKind)> {
        let ocr = wf_ocr::Ocr::new().expect("OCR fixtures require Tesseract English data");
        let image = image::open("tests/fixtures/ocr/relic-picker-3440x1440.png").unwrap().to_rgba8();
        let mut changed = image.clone();
        changed.pixels_mut().for_each(|p| (0..3).for_each(|i| p.0[i] = change(p.0[i])));
        let regions = relic_grid_regions(RelicGrid::Picker);
        let cfg = wf_ocr::gridscan::GridConfig::<()> {
            pre: grid_pre(),
            max_name_coverage: MAX_NAME_COVERAGE,
            min_name_hspan: MIN_NAME_HSPAN,
            name_line_height: Some(RELIC_NAME_LINE_HEIGHT),
            badge_marker: Some('x'),
            badge_cap: RELIC_COUNT_CAP,
            resolve: &|_| None,
            ownership_signal: None,
        };
        let slots = |w, h, phase| regions.slots(w, h, phase).into_iter().map(Into::into).collect::<Vec<_>>();
        let phase = wf_ocr::gridscan::best_phase(&image, slots, &cfg);
        let read = |image: &_, badge: &_| wf_ocr::gridscan::read_badge(image, badge, &ocr, &cfg);
        slots(image.width(), image.height(), phase)
            .into_iter()
            .filter_map(|slot| slot.badge)
            .map(|badge| (read(&image, &badge), read(&changed, &badge)))
            .collect()
    }

    #[test]
    fn a_badge_in_worse_light_is_read_right_or_not_at_all() {
        for (gain, lift) in [(0.6, 0.0), (0.7, 0.0), (0.8, 0.0), (0.8, 25.0), (1.2, 0.0)] {
            let mut checked = 0;
            for (normal, worse) in badges(|c| (f32::from(c) * gain + lift).min(255.0) as u8) {
                if matches!(normal, ObsKind::Count(n) if n > 1) {
                    checked += 1;
                    assert!(worse == normal || worse == ObsKind::Abstain, "{normal:?} read as {worse:?} at {gain}");
                }
            }
            assert!(checked > 0, "no readable reference badges at gain {gain}");
        }
    }
}

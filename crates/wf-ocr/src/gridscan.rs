//! Generic grid-scan/OCR-confirm loop shared by every "scroll a card grid,
//! OCR its cards, trust a value once frames agree" screen scanner (the Void
//! Relics screen today; the Inventory/Sell screen's Prime Parts tab next).
//!
//! A scrolling card grid has no fixed row offset that lines up with the real
//! cards on every frame — the list scrolls continuously, so the true rows sit
//! at an arbitrary sub-pitch offset per frame (see ADR-0006). This module
//! factors out the *screen-agnostic* half of a scan cycle: find this frame's
//! best-aligned vertical phase, OCR each visible card's name + count badge at
//! that phase, and collapse the frame's per-slot reads to one observation per
//! resolved identity. What differs between call sites — crop geometry, how a
//! raw OCR'd name resolves to an identity, whether an ownership-signal icon
//! (like the Void Relics screen's "unowned" eye) exists at all — is supplied
//! per call through [`GridConfig`], not baked in here. The rest of
//! `wf-ocr` is OCR primitives; the grid/slot/frame concepts live here.

use std::collections::HashMap;
use std::hash::Hash;

use image::RgbaImage;

mod cards;
mod scan_loop;
pub use cards::{Card, CardsInView};
pub use scan_loop::{run_scan_loop, ScanCadence, ScanDeadline, ScanLoopBody};

/// An ownership-signal detector: does this slot's search window show a
/// positive "unowned" icon (e.g. the Void Relics screen's eye)?
type OwnershipSignal<'a> = dyn Fn(&RgbaImage, &Rect) -> bool + Sync + 'a;

/// A rectangle in screen/window pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// One card's crop rectangles at a given scan phase.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    /// The item name text.
    pub name: Rect,
    /// The owned-count badge (e.g. relic's `xNN`, Inventory's `✓N`).
    /// `None` if it's out of view: nothing to read, but not a missing badge.
    pub badge: Option<Rect>,
    /// Search window for an optional ownership-signal icon (present for the
    /// Void Relics screen's "unowned" eye; `None` for screens with no such
    /// signal, like the Inventory/Sell screen, which never lists a 0-owned
    /// card).
    pub ownership: Option<Rect>,
}

/// What one frame concluded about one card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObsKind {
    /// The badge read as this value (a genuinely blank badge means 1 owned —
    /// both known screens' convention for "no badge shown").
    Count(u32),
    /// The card resolved to an identity but its badge was present-yet-
    /// unreadable, so this frame casts no count vote rather than guessing.
    Abstain,
    /// The ownership-signal icon matched — positive proof of zero owned.
    Unowned,
}

/// One card's resolved reading, collapsed across a single frame's slots.
#[derive(Debug, Clone)]
pub struct Observation<T> {
    pub key: T,
    pub kind: ObsKind,
}

/// What one frame of a card grid showed.
pub struct GridScan<T> {
    pub observations: Vec<Observation<T>>,
    /// The cards that resolved, and where.
    pub cards: Vec<Card<T>>,
}

/// Per-call-site configuration: geometry and identity resolution differ by
/// screen; the scan/dedupe/agreement mechanics below don't.
pub struct GridConfig<'a, T> {
    pub pre: crate::Preprocess,
    /// Ink-coverage band for a name crop to count as real text — screens
    /// phase-align on this before paying for an OCR call.
    pub max_name_coverage: f32,
    /// Minimum horizontal ink spread (fraction of crop width) for a name crop
    /// to count as a name *line* rather than a narrower label (e.g. a count
    /// badge) during phase alignment.
    pub min_name_hspan: f32,
    /// The height of one line of name text as a fraction of the name crop, if
    /// names here are single lines (a few may wrap). Aligns rows exactly, and
    /// tells names from artwork that lines up just as well.
    pub name_line_height: Option<f32>,
    /// The character every badge on this screen starts with, if it is one the
    /// text reader knows. Badges are then read as that and digits only.
    pub badge_marker: Option<char>,
    /// Plausibility cap for a parsed badge value (see [`crate::parse_badge`]).
    pub badge_cap: u32,
    /// Resolve a card's raw OCR'd (block-mode, newline-joined) name text to
    /// this screen's identity type. Returns `None` for anything that doesn't
    /// match the catalogue, so it casts no vote rather than guessing.
    pub resolve: &'a (dyn Fn(&str) -> Option<T> + Sync),
    /// Detect a positive "unowned" signal for a slot's ownership window (the
    /// Void Relics screen's eye icon). `None` when the screen has no such
    /// signal at all.
    pub ownership_signal: Option<&'a OwnershipSignal<'a>>,
}

/// Preprocessing for a card grid: 4× upscale, light-on-dark threshold —
/// tuned once against the Void Relics screen and reused as-is for every
/// other grid screen calibrated against the same in-game UI text style.
pub fn default_grid_preprocess() -> crate::Preprocess {
    crate::Preprocess { scale: 4, threshold: 140, light_text: true }
}

/// Crop a slot rectangle out of a frame.
pub fn crop_rect(image: &RgbaImage, r: &Rect) -> RgbaImage {
    image::imageops::crop_imm(image, r.x, r.y, r.w, r.h).to_image()
}

/// How many phases of a row pitch to sample when picking the best-aligned
/// vertical offset (see [`best_phase`]).
const PHASE_SAMPLES: u32 = 12;

/// The vertical phase (fraction of a row pitch, in `0.0..1.0`) whose name
/// band best lands on real text this frame. The grid scrolls continuously, so
/// the true rows sit at an arbitrary sub-pitch offset; this scores a handful
/// of phases by how many name crops have text-like ink coverage — cheaply,
/// with **no** OCR and no upscale — and keeps the best. This is what makes
/// one aligned OCR pass enough per frame, instead of OCR-ing every phase.
pub fn best_phase<T>(
    image: &RgbaImage,
    slots_for_phase: impl Fn(u32, u32, f32) -> Vec<Slot>,
    cfg: &GridConfig<'_, T>,
) -> f32 {
    let coarse = crate::Preprocess { scale: 1, threshold: 140, light_text: true };
    if let Some(line_height) = cfg.name_line_height {
        return phase_of_lines(image, slots_for_phase, cfg, coarse, line_height);
    }
    (0..PHASE_SAMPLES)
        .map(|p| {
            let phase = p as f32 / PHASE_SAMPLES as f32;
            let score = slots_for_phase(image.width(), image.height(), phase)
                .iter()
                .filter(|s| {
                    // A name line spreads across the crop; a badge is also
                    // text but narrow, so require horizontal spread too.
                    crate::looks_like_name_line(
                        &crop_rect(image, &s.name),
                        coarse,
                        cfg.max_name_coverage,
                        cfg.min_name_hspan,
                    )
                })
                .count();
            (p, score)
        })
        .max_by_key(|&(_, score)| score)
        .map(|(p, _)| p as f32 / PHASE_SAMPLES as f32)
        .unwrap_or(0.0)
}

/// [`best_phase`] for a grid whose names are known to be single lines of text.
/// Artwork can look like text by coverage and spread alone, and lines up card
/// after card just as names do; what it doesn't do is keep its ink within the
/// height of one line. Where that line sits in the crop also says how far off
/// the sampled phase is, so the result is exact rather than the nearest sample.
fn phase_of_lines<T>(
    image: &RgbaImage,
    slots_for_phase: impl Fn(u32, u32, f32) -> Vec<Slot>,
    cfg: &GridConfig<'_, T>,
    pre: crate::Preprocess,
    line_height: f32,
) -> f32 {
    let slots = |phase| slots_for_phase(image.width(), image.height(), phase);
    let total = |lines: &[Line]| lines.iter().map(|l| l.weight).sum::<f32>();

    let mut best = (0.0, Vec::new());
    for p in 0..PHASE_SAMPLES {
        let phase = p as f32 / PHASE_SAMPLES as f32;
        let lines: Vec<Line> = slots(phase)
            .iter()
            .map(|s| crop_rect(image, &s.name))
            .filter(|crop| crate::looks_like_name_line(crop, pre, cfg.max_name_coverage, cfg.min_name_hspan))
            .filter_map(|crop| find_line(&crop, pre, line_height))
            .collect();
        if total(&lines) > total(&best.1) {
            best = (phase, lines);
        }
    }
    let (phase, mut lines) = best;

    // The weighted median, so a few names wrapped onto a second line, or cut
    // off by the edge of the list, don't pull the rest along.
    lines.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    let half = total(&lines) / 2.0;
    let mut sum = 0.0;
    let offset = lines.iter().find(|l| {
        sum += l.weight;
        sum >= half
    });
    let row_pitch = match (slots(0.0).first(), slots(0.5).first()) {
        (Some(a), Some(b)) if b.name.y > a.name.y => 2.0 * (b.name.y - a.name.y) as f32,
        _ => return phase,
    };
    (phase + offset.map_or(0.0, |l| l.offset) / row_pitch).rem_euclid(1.0)
}

/// The line of text a name crop most likely holds.
struct Line {
    /// How much the crop looks like one centred line, `0.0..=1.0`.
    weight: f32,
    /// How far below the crop's centre the line sits, in pixels.
    offset: f32,
}

/// Find the `line_height` (a fraction of the crop's height) of `crop` that
/// holds the most ink. `None` if that's no more than half of it.
fn find_line(crop: &RgbaImage, pre: crate::Preprocess, line_height: f32) -> Option<Line> {
    let ink = crate::preprocess(crop, pre);
    let rows: Vec<u32> = ink.rows().map(|row| row.filter(|p| p.0[0] == 0).count() as u32).collect();
    let band = ((rows.len() as f32 * line_height).round() as usize).max(1);
    let sums: Vec<u32> = rows.windows(band).map(|w| w.iter().sum()).collect();
    let most = *sums.iter().max()?;
    // Text shorter than the band fits in several places: take the middle one.
    let (first, last) = (sums.iter().position(|s| *s == most)?, sums.iter().rposition(|s| *s == most)?);

    let half_height = rows.len() as f32 / 2.0;
    let offset = (first + last) as f32 / 2.0 + band as f32 / 2.0 - half_height;
    let share = most as f32 / rows.iter().sum::<u32>().max(1) as f32;
    let weight = (share - 0.5) * 2.0 * (1.0 - offset.abs() / half_height);
    (weight > 0.0).then_some(Line { weight, offset })
}

/// OCR every visible card in `image` at its best-aligned phase (see
/// [`best_phase`]) and collapse the frame to one observation per resolved
/// identity (see [`dedupe_frame`]). Cards are OCR'd concurrently — each slot
/// shells out to tesseract, so dozens of calls run in parallel across cores
/// instead of serially.
pub fn scan_grid<T: Clone + Eq + Hash + Send>(
    image: &RgbaImage,
    ocr: &crate::Ocr,
    slots_for_phase: impl Fn(u32, u32, f32) -> Vec<Slot>,
    cfg: &GridConfig<'_, T>,
) -> GridScan<T> {
    let phase = best_phase(image, &slots_for_phase, cfg);
    let slots = slots_for_phase(image.width(), image.height(), phase);

    let resolved: Vec<Option<(Card<T>, ObsKind)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = slots
            .iter()
            .map(|slot| {
                scope.spawn(|| {
                    let name_crop = crop_rect(image, &slot.name);
                    // Even at the aligned phase, some columns land on artwork
                    // or empty cells; skip those before paying for OCR.
                    if !crate::looks_like_text(&name_crop, cfg.pre, cfg.max_name_coverage) {
                        return None;
                    }
                    let key = read_name(&name_crop, ocr, cfg)?;
                    let kind = read_slot_badge(image, slot, ocr, cfg);
                    Some((Card { key, name: slot.name }, kind))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let (cards, kinds): (Vec<_>, Vec<_>) = resolved.into_iter().flatten().unzip();
    let observations = dedupe_frame(cards.iter().map(|c| c.key.clone()).zip(kinds));
    GridScan { observations, cards }
}

/// Resolve one already-identified slot's ownership state: an ownership
/// signal match (the Void Relics screen's "unowned" eye) wins outright and
/// skips the badge read entirely; everything else — including screens with
/// no `ownership_signal` at all, like the Inventory/Sell screen — falls
/// through to reading the count badge.
fn read_slot_badge<T>(
    image: &RgbaImage,
    slot: &Slot,
    ocr: &crate::Ocr,
    cfg: &GridConfig<'_, T>,
) -> ObsKind {
    match (cfg.ownership_signal, slot.ownership) {
        (Some(signal), Some(window)) if signal(image, &window) => ObsKind::Unowned,
        _ => slot.badge.map_or(ObsKind::Abstain, |badge| read_badge(image, &badge, ocr, cfg)),
    }
}

/// A dimmed badge is still lighter than this, though too dark to read.
const DIM_TEXT: u8 = 70;

/// How high a badge's digits are, as a fraction of its crop. Its marker, an
/// `x`, is lower.
const DIGIT_HEIGHT: std::ops::RangeInclusive<f32> = 0.37..=0.52;

fn digit_bounds(ink: &image::GrayImage) -> Vec<Rect> {
    let mut digits = crate::glyph_bounds(ink);
    digits.retain(|r| DIGIT_HEIGHT.contains(&(r.h as f32 / ink.height() as f32)) && r.w < r.h);
    digits.sort_unstable_by_key(|r| r.x);
    digits
}

/// In the relic font, 6 and 8 have a stroke on the lower left where 5 has a gap.
/// Thin strokes can break at the threshold, so check a band rather than a closed loop.
fn lower_left_stroke(ink: &image::GrayImage, r: Rect) -> bool {
    let rows = r.h * 3 / 5..r.h * 3 / 4;
    let height = rows.len();
    let filled = rows.filter(|y| {
        (0..r.w.div_ceil(3)).any(|x| ink.get_pixel(r.x + x, r.y + y)[0] == 0)
    }).count();
    filled * 2 > height
}

fn matches_digits(ink: &image::GrayImage, text: &str) -> bool {
    let digits = digit_bounds(ink);
    text.len() == digits.len() && text.bytes().zip(digits).all(|(digit, r)| match digit {
        b'6' | b'8' => lower_left_stroke(ink, r),
        b'5' => !lower_left_stroke(ink, r),
        _ => true,
    })
}

/// Read one card's count badge: a blank crop means the player owns exactly
/// one (both known screens' convention for "no badge shown"); otherwise a
/// strict parse, abstaining on anything unreadable rather than guessing (see
/// [`crate::parse_badge`]).
///
/// The text reader can drop a digit, and does so again on every frame of the
/// same view, so agreement between frames doesn't catch it. With a
/// `badge_marker`, check the digit count and reject inconsistent shapes.
pub fn read_badge<T>(
    image: &RgbaImage,
    badge: &Rect,
    ocr: &crate::Ocr,
    cfg: &GridConfig<'_, T>,
) -> ObsKind {
    let crop = crop_rect(image, badge);
    if crate::is_blank(&crop, cfg.pre) {
        let dim = crate::Preprocess { scale: 1, threshold: DIM_TEXT, light_text: true };
        let dimmed = cfg.badge_marker.is_some() && !digit_bounds(&crate::preprocess(&crop, dim)).is_empty();
        return if dimmed { ObsKind::Abstain } else { ObsKind::Count(1) };
    }
    let text = match cfg.badge_marker {
        Some(marker) => {
            // Not upscaled: badges are large as they are, and measurably read
            // worse enlarged (issue #124).
            let pre = crate::Preprocess { scale: 1, ..cfg.pre };
            ocr.recognize_only(&crop, pre, crate::PageMode::Line, &format!("{marker}0123456789"))
                .ok()
                .filter(|text| text.strip_prefix(marker).is_some_and(|digits| {
                    matches_digits(&crate::preprocess(&crop, pre), digits)
                }))
        }
        None => ocr.recognize(&crop, cfg.pre, crate::PageMode::Line).ok(),
    };
    match crate::parse_badge(&text.unwrap_or_default(), cfg.badge_cap) {
        Some(n) => ObsKind::Count(n),
        None => ObsKind::Abstain,
    }
}

/// Read and resolve a card's name. `None` if it doesn't read as one.
pub fn read_name<T>(crop: &RgbaImage, ocr: &crate::Ocr, cfg: &GridConfig<'_, T>) -> Option<T> {
    let resolve = |crop: &RgbaImage| {
        let raw = ocr.recognize(crop, cfg.pre, crate::PageMode::Block).unwrap_or_default();
        (cfg.resolve)(&raw.replace('\n', " "))
    };
    // The line alone first: scraps of the artwork above it confuse the reader.
    // Otherwise the whole crop, as some names wrap onto a second line.
    single_line(crop, cfg).and_then(|line| resolve(&line)).or_else(|| resolve(crop))
}

/// The line of text in the middle of a name crop. `None` if this screen's names
/// aren't single lines, or if there is anything below the line: this could then
/// be the first line of two, and its text alone would pass for another name (a
/// relic's refinement is on the second).
fn single_line<T>(crop: &RgbaImage, cfg: &GridConfig<'_, T>) -> Option<RgbaImage> {
    let (w, h) = crop.dimensions();
    let line_h = ((h as f32 * cfg.name_line_height? * 1.25).round() as u32).min(h);
    let top = (h - line_h) / 2;
    let below = image::imageops::crop_imm(crop, 0, top + line_h, w, h - top - line_h).to_image();
    crate::is_blank(&below, cfg.pre)
        .then(|| image::imageops::crop_imm(crop, 0, top, w, line_h).to_image())
}

/// Collapse a frame's per-slot reads to one [`Observation`] per identity.
/// Owned reads win over an ownership-signal flag for the same identity
/// (never zero on an ambiguous frame); an owned count is trusted only if
/// every slot that read one agrees, otherwise the frame abstains for that
/// identity.
pub fn dedupe_frame<T: Eq + Hash + Clone>(
    reads: impl Iterator<Item = (T, ObsKind)>,
) -> Vec<Observation<T>> {
    let mut groups: HashMap<T, Vec<ObsKind>> = HashMap::new();
    for (key, kind) in reads {
        groups.entry(key).or_default().push(kind);
    }
    groups
        .into_iter()
        .map(|(key, kinds)| {
            let counts: Vec<u32> = kinds
                .iter()
                .filter_map(|k| if let ObsKind::Count(n) = k { Some(*n) } else { None })
                .collect();
            let owned_reads =
                counts.len() + kinds.iter().filter(|k| matches!(k, ObsKind::Abstain)).count();
            let has_unowned = kinds.iter().any(|k| matches!(k, ObsKind::Unowned));
            let kind = if owned_reads == 0 && has_unowned {
                ObsKind::Unowned
            } else if let Some(&first) = counts.first() {
                // Trust the count only if every slot that read one agrees.
                if counts.iter().all(|&c| c == first) {
                    ObsKind::Count(first)
                } else {
                    ObsKind::Abstain
                }
            } else {
                ObsKind::Abstain // resolved card, but no slot produced a usable count
            };
            Observation { key, kind }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgb: [u8; 3]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba([rgb[0], rgb[1], rgb[2], 255]))
    }

    /// Paint a horizontal "text line" (bright pixels spread across most
    /// columns of one row) into `img` at row `y`, inside `x0..x0+w`.
    fn paint_text_line(img: &mut RgbaImage, x0: u32, y: u32, w: u32) {
        for x in x0..x0 + w {
            if x < img.width() && y < img.height() {
                img.put_pixel(x, y, image::Rgba([240, 240, 240, 255]));
            }
        }
    }

    #[test]
    fn best_phase_picks_the_aligned_offset() {
        // A single row of "cards" repeating every 100px; the real text sits
        // 37px down from phase 0 — best_phase must land near 0.37.
        let mut img = solid(400, 400, [10, 10, 10]);
        let true_offset = 37u32;
        for col in 0..4 {
            paint_text_line(&mut img, col * 100 + 5, true_offset, 60);
        }

        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        let slots_for_phase = |_w: u32, _h: u32, phase: f32| -> Vec<Slot> {
            let y = (100.0 * phase).round() as u32;
            (0..4)
                .map(|col| Slot {
                    name: Rect { x: col * 100, y: y.saturating_sub(4), w: 70, h: 9 },
                    badge: Some(Rect { x: col * 100, y: 0, w: 1, h: 1 }),
                    ownership: None,
                })
                .collect()
        };

        let phase = best_phase(&img, slots_for_phase, &cfg);
        let picked_y = (100.0 * phase).round() as i32;
        assert!(
            (picked_y - true_offset as i32).abs() <= 9,
            "picked phase landed at y={picked_y}, expected near {true_offset}"
        );
    }

    /// Rows of artwork right above rows of names, at every scroll offset: the
    /// artwork is as wide and as evenly spaced, but isn't a line of text.
    #[test]
    fn best_phase_finds_single_line_names_exactly_among_artwork() {
        const PITCH: u32 = 100;
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: Some(0.3),
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        for scroll in (0..PITCH).step_by(7) {
            let mut img = solid(400, 460, [10, 10, 10]);
            let mut dot = |x: u32, y: i64| {
                if (0..460).contains(&y) {
                    img.put_pixel(x, y as u32, image::Rgba([240, 240, 240, 255]));
                }
            };
            for row in -1..5i64 {
                let name_y = row * i64::from(PITCH) + i64::from(scroll);
                for x in (0..400).filter(|x| x % 100 < 60 && x % 2 == 0) {
                    (-4..4).for_each(|dy| dot(x, name_y + dy));
                    (-55..-10).step_by(4).for_each(|dy| dot(x, name_y + dy));
                }
            }
            let slots_for_phase = |_w: u32, _h: u32, phase: f32| -> Vec<Slot> {
                let first = (100.0 + PITCH as f32 * phase).round() as u32;
                (0..12)
                    .map(|i| Slot {
                        name: Rect { x: i % 4 * 100, y: first + i / 4 * PITCH - 15, w: 60, h: 30 },
                        badge: Some(Rect { x: 0, y: 0, w: 1, h: 1 }),
                        ownership: None,
                    })
                    .collect()
            };
            let off = best_phase(&img, slots_for_phase, &cfg) * PITCH as f32 - scroll as f32;
            let off = off.rem_euclid(PITCH as f32);
            assert!(off.min(PITCH as f32 - off) <= 1.0, "off by {off} at scroll {scroll}");
        }
    }

    #[test]
    fn a_name_with_a_second_line_is_never_read_as_its_first_alone() {
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: Some(0.3),
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        let mut crop = solid(100, 80, [10, 10, 10]);
        (36..44).for_each(|y| paint_text_line(&mut crop, 10, y, 80));
        (0..6).for_each(|y| paint_text_line(&mut crop, 30, y, 10)); // artwork above
        let line = single_line(&crop, &cfg).expect("one line");
        assert_eq!(line.dimensions(), (100, 30));
        assert!(line.pixels().any(|p| p.0[0] == 240));

        (66..74).for_each(|y| paint_text_line(&mut crop, 30, y, 40));
        assert!(single_line(&crop, &cfg).is_none());
    }

    #[test]
    fn reject_fives_misread_as_sixes_or_eights_even_when_the_digit_count_matches() {
        let mut ink = image::GrayImage::from_pixel(24, 22, image::Luma([255]));
        for (y, row) in [
            "#####   .###.   .###.",
            "#....   #....   #...#",
            "#....   #....   #...#",
            "#....   #....   #...#",
            "####.   ####.   .###.",
            "....#   #...#   #...#",
            "....#   #...#   #...#",
            "....#   #...#   #...#",
            "#...#   #...#   #...#",
            ".###.   .###.   .###.",
        ].iter().enumerate() {
            for (x, c) in row.bytes().enumerate() {
                if c == b'#' {
                    ink.put_pixel(x as u32, 6 + y as u32, image::Luma([0]));
                }
            }
        }
        assert!(matches_digits(&ink, "568"));
        for wrong in ["668", "868", "558", "565", "68"] {
            assert!(!matches_digits(&ink, wrong), "{wrong}");
        }
    }

    #[test]
    fn read_badge_blank_crop_means_one() {
        let ocr = crate::Ocr::empty_for_test();
        let img = solid(40, 20, [10, 10, 10]);
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: Some('x'),
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        let kind = read_badge(&img, &Rect { x: 0, y: 0, w: 40, h: 20 }, &ocr, &cfg);
        assert_eq!(kind, ObsKind::Count(1));
    }

    #[test]
    fn a_badge_too_dark_to_read_is_unknown_not_one() {
        let mut img = solid(120, 48, [10, 10, 10]);
        for (x, y) in (14..35).flat_map(|y| (55..62).map(move |x| (x, y))) {
            img.put_pixel(x, y, image::Rgba([100, 100, 100, 255]));
        }
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: Some('x'),
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        let kind = read_badge(&img, &Rect { x: 0, y: 0, w: 120, h: 48 }, &crate::Ocr::empty_for_test(), &cfg);
        assert_eq!(kind, ObsKind::Abstain);
    }

    /// Testing Decisions (issue #37): badge-parsing/blank-means-1 behavior is
    /// correct both for a Relics-style config with an eye-icon ownership
    /// signal and for an Inventory-style config with none — exercised here
    /// via `read_slot_badge` directly, so no real (non-blank) crop ever
    /// reaches the OCR pool.
    #[test]
    fn read_slot_badge_blank_means_one_with_no_ownership_signal() {
        // Inventory-style config: the screen has no ownership-signal icon at
        // all, and this slot has no ownership window either.
        let img = solid(40, 20, [10, 10, 10]);
        let slot = Slot {
            name: Rect { x: 0, y: 0, w: 1, h: 1 },
            badge: Some(Rect { x: 0, y: 0, w: 40, h: 20 }),
            ownership: None,
        };
        let ocr = crate::Ocr::empty_for_test();
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        assert_eq!(read_slot_badge(&img, &slot, &ocr, &cfg), ObsKind::Count(1));
    }

    #[test]
    fn a_badge_out_of_view_is_unknown_not_one() {
        let slot = Slot { name: Rect { x: 0, y: 0, w: 1, h: 1 }, badge: None, ownership: None };
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: None,
        };
        let kind = read_slot_badge(&solid(40, 20, [10, 10, 10]), &slot, &crate::Ocr::empty_for_test(), &cfg);
        assert_eq!(kind, ObsKind::Abstain);
    }

    #[test]
    fn read_slot_badge_eye_signal_wins_over_the_badge_read() {
        // Relics-style config: the eye icon matches, so the (blank, would
        // otherwise read as 1) badge is never even consulted.
        let img = solid(40, 20, [10, 10, 10]);
        let slot = Slot {
            name: Rect { x: 0, y: 0, w: 1, h: 1 },
            badge: Some(Rect { x: 0, y: 0, w: 40, h: 20 }),
            ownership: Some(Rect { x: 0, y: 0, w: 10, h: 10 }),
        };
        let ocr = crate::Ocr::empty_for_test();
        let always_eye = |_: &RgbaImage, _: &Rect| true;
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: Some(&always_eye),
        };
        assert_eq!(read_slot_badge(&img, &slot, &ocr, &cfg), ObsKind::Unowned);
    }

    #[test]
    fn read_slot_badge_falls_through_to_the_badge_when_the_eye_signal_misses() {
        let img = solid(40, 20, [10, 10, 10]);
        let slot = Slot {
            name: Rect { x: 0, y: 0, w: 1, h: 1 },
            badge: Some(Rect { x: 0, y: 0, w: 40, h: 20 }),
            ownership: Some(Rect { x: 0, y: 0, w: 10, h: 10 }),
        };
        let ocr = crate::Ocr::empty_for_test();
        let never_eye = |_: &RgbaImage, _: &Rect| false;
        let cfg: GridConfig<'_, ()> = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: None,
            badge_cap: 99,
            resolve: &|_| None,
            ownership_signal: Some(&never_eye),
        };
        // Eye signal missed → falls through to the (blank → 1) badge read.
        assert_eq!(read_slot_badge(&img, &slot, &ocr, &cfg), ObsKind::Count(1));
    }

    #[test]
    fn dedupe_frame_trusts_agreeing_counts_and_abstains_on_disagreement() {
        let reads = vec![
            ("A".to_string(), ObsKind::Count(5)),
            ("A".to_string(), ObsKind::Count(5)),
            ("B".to_string(), ObsKind::Count(3)),
            ("B".to_string(), ObsKind::Count(9)), // disagrees with the first
        ];
        let out = dedupe_frame(reads.into_iter());
        let a = out.iter().find(|o| o.key == "A").unwrap();
        assert_eq!(a.kind, ObsKind::Count(5));
        let b = out.iter().find(|o| o.key == "B").unwrap();
        assert_eq!(b.kind, ObsKind::Abstain);
    }

    #[test]
    fn dedupe_frame_owned_read_wins_over_unowned_signal() {
        let reads = vec![
            ("A".to_string(), ObsKind::Unowned),
            ("A".to_string(), ObsKind::Count(2)),
        ];
        let out = dedupe_frame(reads.into_iter());
        assert_eq!(out[0].kind, ObsKind::Count(2));
    }

    #[test]
    fn dedupe_frame_pure_unowned_signal_reports_unowned() {
        let reads = vec![("A".to_string(), ObsKind::Unowned)];
        let out = dedupe_frame(reads.into_iter());
        assert_eq!(out[0].kind, ObsKind::Unowned);
    }

    #[test]
    fn scan_grid_skips_blank_slots_before_ever_reaching_ocr() {
        // A fully blank frame: every candidate name crop fails
        // `looks_like_text`, so scan_grid must never call `resolve` or reach
        // the OCR pool (a stub pool would panic on a real recognize() call —
        // its absence here is the proof this path was never taken).
        let img = solid(300, 300, [10, 10, 10]);
        let panics_if_called = |_: &str| -> Option<String> {
            panic!("resolve must not be called for a slot that never looked like text")
        };
        let cfg = GridConfig {
            pre: default_grid_preprocess(),
            max_name_coverage: 0.30,
            min_name_hspan: 0.35,
            name_line_height: None,
            badge_marker: None,
            badge_cap: 99,
            resolve: &panics_if_called,
            ownership_signal: None,
        };
        let slots_for_phase = |_w: u32, _h: u32, _phase: f32| -> Vec<Slot> {
            vec![Slot {
                name: Rect { x: 0, y: 45, w: 120, h: 10 },
                badge: Some(Rect { x: 200, y: 200, w: 20, h: 10 }),
                ownership: None,
            }]
        };
        let ocr = crate::Ocr::empty_for_test();
        let out = scan_grid(&img, &ocr, slots_for_phase, &cfg);
        assert!(out.observations.is_empty() && out.cards.is_empty());
    }
}

//! Renders the live-Fissure info panel to a [`Canvas`].

use anyhow::Result;
pub use fontdue::Font;
use wf_data::worldstate::{FissureFilter, WorldState};

use crate::canvas::{Canvas, Color};

/// Fixed panel width in pixels.
pub const WIDTH: u32 = 460;

const PAD: i32 = 16;
const FONT_PX: f32 = 16.0;
const TITLE_PX: f32 = 13.0;
const LINE_H: i32 = 22;
const MAX_FISSURES: usize = 7;

// Palette.
const BG: Color = Color::rgba(18, 20, 26, 235);
const TITLE: Color = Color::rgb(120, 200, 255);
const TEXT: Color = Color::rgb(220, 224, 230);
const DIM: Color = Color::rgb(150, 156, 166);

/// Candidate monospace fonts, first existing wins. Each family is listed
/// under its Fedora path, then its Arch one (Arch-based distros like CachyOS
/// use per-family directories without the `-fonts` suffix, plus a shared
/// `TTF/`).
const FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/liberation-mono-fonts/LiberationMono-Regular.ttf",
    "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
    "/usr/share/fonts/google-noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/adwaita-mono-fonts/AdwaitaMono-Regular.ttf",
    "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
];

/// Load a monospace font from the first available candidate path.
pub fn load_font() -> Result<Font> {
    for path in FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = Font::from_bytes(bytes, fontdue::FontSettings::default()) {
                tracing::info!("overlay font: {path}");
                return Ok(font);
            }
        }
    }
    anyhow::bail!(
        "no monospace font found in {:?}; install one or set a path",
        FONT_CANDIDATES
    )
}

/// Colour for a relic tier badge.
fn tier_color(tier: &str) -> Color {
    match tier {
        "Lith" => Color::rgb(176, 176, 176),
        "Meso" => Color::rgb(126, 200, 227),
        "Neo" => Color::rgb(240, 198, 120),
        "Axi" => Color::rgb(210, 150, 255),
        "Requiem" => Color::rgb(255, 120, 120),
        _ => TEXT,
    }
}

/// Render the panel for `ws` and return the finished canvas. `filter`
/// narrows which active fissures show (e.g. only Axi Capture); an inactive
/// (default) filter shows every active fissure, matching prior behavior.
/// `api_unreachable` is true when the last worldstate fetch failed (see
/// `consecutive_failures` in `run_overlay`) — an empty fissure list then
/// means "no live data", not "the filter matched nothing", and the panel
/// says so instead of implying the filter is at fault.
pub fn render_panel(
    ws: &WorldState,
    font: &Font,
    filter: &FissureFilter,
    api_unreachable: bool,
) -> Canvas {
    let mut fissures: Vec<_> =
        ws.fissures.iter().filter(|f| f.active() && filter.matches(f)).collect();
    // Prioritise normal fissures (best for relic running) over Steel Path, then
    // Void Storms; within a group keep the API order.
    fissures.sort_by_key(|f| (f.is_hard, f.is_storm));
    let shown = fissures.len().min(MAX_FISSURES);

    // Compute height from the rows we will draw.
    let mut rows = 1; // title
    rows += shown as i32; // fissures
    rows += 1; // "+N more" or spacing
    let height = (PAD * 2 + rows * LINE_H) as u32;

    let mut canvas = Canvas::new(WIDTH, height);
    canvas.fill_round_rect(0, 0, WIDTH, height, 12, BG);

    let mut y = PAD + 14; // baseline of first line

    // Title.
    canvas.draw_text(font, "WARFRAME — LIVE", PAD as f32, y as f32, TITLE_PX, TITLE);
    y += LINE_H;

    // Fissures, laid out in fixed monospace columns so the ETA never overlaps
    // the label. Column plan (in chars): [badge 8][label ...][eta 11, right].
    let charw = font.metrics('0', FONT_PX).advance_width;
    const BADGE_COLS: usize = 8;
    const ETA_COLS: usize = 10;
    let total_cols = ((WIDTH as f32 - 2.0 * PAD as f32) / charw).floor() as usize;
    let label_cols = total_cols.saturating_sub(BADGE_COLS + ETA_COLS);
    let label_x = PAD as f32 + BADGE_COLS as f32 * charw;

    for f in fissures.iter().take(MAX_FISSURES) {
        // Tier badge.
        canvas.draw_text(font, &f.tier, PAD as f32, y as f32, FONT_PX, tier_color(&f.tier));
        // Mission · node, truncated to its column.
        let label = truncate(&format!("{} · {}", f.mission_type, f.node), label_cols);
        canvas.draw_text(font, &label, label_x, y as f32, FONT_PX, TEXT);
        // ETA (+ SP tag), right-aligned to the panel edge.
        let sp = if f.is_hard { " SP" } else { "" };
        let eta = format!("{}{}", f.eta(), sp);
        let eta_w = Canvas::text_width(font, &eta, FONT_PX);
        canvas.draw_text(font, &eta, WIDTH as f32 - PAD as f32 - eta_w, y as f32, FONT_PX, DIM);
        y += LINE_H;
    }
    if fissures.len() > MAX_FISSURES {
        let more = format!("+{} more fissures", fissures.len() - MAX_FISSURES);
        canvas.draw_text(font, &more, PAD as f32, y as f32, FONT_PX, DIM);
    } else if fissures.is_empty() && api_unreachable {
        // A failed fetch means the empty list reflects stale/missing data,
        // not a real "nothing matches" — say so rather than blaming the
        // filter (or, worse, implying nothing is active right now).
        canvas.draw_text(
            font,
            "Live data unavailable — API unreachable",
            PAD as f32,
            y as f32,
            FONT_PX,
            DIM,
        );
    } else if fissures.is_empty() && filter.is_active() {
        // Distinguish "the filter matched nothing" from "nothing is active
        // right now" (the latter keeps today's blank body).
        canvas.draw_text(font, "No fissures match filter", PAD as f32, y as f32, FONT_PX, DIM);
    }

    canvas
}

/// One reward row for the reward-result panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewardRow {
    pub name: String,
    pub plat: Option<u32>,
    /// Whether this is the overall best pick, per `wf_relic::best_pick`
    /// (highest plat, unless a close unmastered reward outranks it).
    pub best_pick: bool,
    /// Whether the built item this reward belongs to is already mastered.
    pub mastered: bool,
    /// How many of this Prime Part the player already owns, per the
    /// Inventory/Sell screen scan — `None` when unscanned (unknown, never a
    /// guessed `0`) or when the row is mastered (see [`render_reward_panel`]:
    /// only rendered on unmastered rows).
    pub owned_count: Option<u32>,
    /// Whether every relic that can drop this reward is itself vaulted.
    pub vaulted: bool,
    /// Whether the player has hand-marked this reward's Prime Part as wanted
    /// (see ADR-0004). Independent of `mastered` — both can be true at once
    /// (e.g. wishlisted, then mastered without unmarking); `mastered` wins
    /// the shared marker column when that happens (see `render_reward_panel`).
    pub wishlisted: bool,
}

// Reward panel palette.
const BEST_BG: Color = Color::rgba(40, 70, 45, 235);
const PLAT: Color = Color::rgb(120, 200, 255);
const MASTERED: Color = Color::rgb(130, 200, 140);
const VAULTED: Color = Color::rgb(235, 165, 70);
const WISHLIST: Color = Color::rgb(230, 200, 90);

/// Which relic to pick, and which not to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelicMark {
    Best(String),
    SaveForSquad(String),
    SpareRad(String),
    BestAndSpare(String),
}

/// What to write on one relic card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelicLabel {
    /// The card's top-right corner.
    pub right: i32,
    pub top: i32,
    pub mark: Option<RelicMark>,
    pub vaulted: bool,
    pub plat: Option<u32>,
}

/// Leave the count badge at the opposite corner clear. A recommendation
/// and its reason can both appear above the vault and listing price.
pub fn relic_label_size(scale: f32) -> (i32, i32) {
    ((125.0 * scale).ceil() as i32, 4 * (28.0 * scale).round() as i32)
}

/// Draw `labels` in their cards' top-right corners, on a transparent
/// `width`×`height` canvas. `scale` is 1.0 for a 1440 pixels high game.
pub fn render_relic_labels(labels: &[RelicLabel], (width, height): (u32, u32), scale: f32, font: &Font) -> Canvas {
    let px = 22.0 * scale;
    let (max_width, height_limit) = relic_label_size(scale);
    let (pad, line_h) = ((7.0 * scale).round() as i32, height_limit / 4);
    let available = (max_width - 2 * pad - 1).max(1) as f32;
    let mut canvas = Canvas::new(width, height);
    for label in labels {
        let mark = label.mark.as_ref().map(|mark| match mark {
            RelicMark::Best(reason) => ("BEST", reason, BG, MASTERED),
            RelicMark::SaveForSquad(reason) => ("SQUAD", reason, TEXT, BG),
            RelicMark::SpareRad(reason) => ("RAD", reason, BG, WISHLIST),
            RelicMark::BestAndSpare(reason) => ("BEST+RAD", reason, BG, MASTERED),
        });
        let price = label.plat.map(|plat| format!("{plat}p"));
        let lines = [
            mark.map(|(title, _, fg, bg)| (title, fg, bg, px)),
            mark.map(|(_, reason, _, _)| (reason.as_str(), TEXT, BG, 18.0 * scale)),
            label.vaulted.then_some(("VLT", VAULTED, BG, px)),
            price.as_deref().map(|price| (price, PLAT, BG, px)),
        ];
        let mut y = label.top;
        for (text, color, background, px) in lines.into_iter().flatten() {
            let px = px.min(px * available / Canvas::text_width(font, text, px));
            let text_w = Canvas::text_width(font, text, px).ceil() as i32;
            let x = label.right - text_w - 2 * pad;
            canvas.fill_round_rect(x, y, (text_w + 2 * pad) as u32, line_h as u32, pad as u32 / 2, background);
            canvas.draw_text(font, text, (x + pad) as f32, y as f32 + line_h as f32 * 0.75, px, color);
            y += line_h;
        }
    }
    canvas
}

/// Which marker (if any) a `RewardRow` draws in the shared mastery/wishlist
/// column — mastery always wins when a row is somehow both (see
/// `RewardRow::wishlisted`'s docs). Exists so the mutual-exclusivity rule can
/// be asserted directly on `RewardRow` input/output rather than only via
/// rendered pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowMarker {
    Mastery,
    Wishlist,
    None,
}

fn row_marker(row: &RewardRow) -> RowMarker {
    if row.mastered {
        RowMarker::Mastery
    } else if row.wishlisted {
        RowMarker::Wishlist
    } else {
        RowMarker::None
    }
}

// Mastery emblem (laurel wreath): reserved left-column width + gap, and the drawn
// wreath size.
const MARK_W: u32 = 20;
const MARK_GAP: u32 = 6;
const MARK_INNER_W: u32 = 18;
const MARK_H: u32 = 16;

// Vaulted badge: reserved column width (in chars, "VLT" + a gap) right before
// the plat column.
const VAULT_COLS: f32 = 4.0;

/// Render the relic reward-choice result panel: each choice with its plat/ducat
/// value, the best-pick row highlighted.
pub fn render_reward_panel(rows: &[RewardRow], font: &Font) -> Canvas {
    let n = rows.len().max(1) as i32;
    let height = (PAD * 2 + (n + 1) * LINE_H) as u32;
    let mut canvas = Canvas::new(WIDTH, height);
    canvas.fill_round_rect(0, 0, WIDTH, height, 12, BG);

    let mut y = PAD + 14;
    canvas.draw_text(font, "RELIC REWARD — BEST PICK", PAD as f32, y as f32, TITLE_PX, TITLE);
    y += LINE_H;

    let charw = font.metrics('0', FONT_PX).advance_width;
    let plat_x = WIDTH as f32 - PAD as f32 - 6.0 * charw; // "NNNNp"
    // Reserve a column for the vaulted badge so it never collides with a long
    // name, whether or not the row is actually vaulted.
    let vault_x = plat_x - VAULT_COLS * charw;
    // Reserve a left column for the mastery emblem so names stay aligned whether or
    // not a row is mastered.
    let name_x = PAD as f32 + MARK_W as f32 + MARK_GAP as f32;
    let name_cols = ((vault_x - name_x) / charw).floor() as usize;

    for r in rows {
        // Highlight the best-pick row.
        if r.best_pick {
            canvas.fill_round_rect(
                (PAD / 2) as u32 as i32,
                y - 15,
                WIDTH - PAD as u32,
                LINE_H as u32,
                6,
                BEST_BG,
            );
        }
        // Mastery emblem in front of the name for items already mastered; a
        // wishlist star for wanted-but-unmastered items — the same reserved
        // column (see `row_marker`'s mutual-exclusivity rule).
        match row_marker(r) {
            RowMarker::Mastery => {
                let mark_x = PAD + (MARK_W as i32 - MARK_INNER_W as i32) / 2;
                canvas.draw_mastery_mark(mark_x, y - MARK_H as i32 + 1, MARK_INNER_W, MARK_H, MASTERED);
            }
            RowMarker::Wishlist => {
                let mark_x = PAD + (MARK_W as i32 - MARK_INNER_W as i32) / 2;
                canvas.draw_star_mark(mark_x, y - MARK_H as i32 + 1, MARK_INNER_W, MARK_H, WISHLIST);
            }
            RowMarker::None => {}
        }
        let star = if r.best_pick { "* " } else { "  " };
        let label = format!("{star}{}", r.name);
        // Mastered items are dimmed (you already have them for mastery).
        let name_color = if r.mastered { DIM } else { TEXT };
        let truncated_label = truncate(&label, name_cols);
        canvas.draw_text(font, &truncated_label, name_x, y as f32, FONT_PX, name_color);

        // Owned Prime Part count, dim, right after the name — unmastered rows
        // only (mastered rows have nothing left to count towards; see the
        // reserved mastery-emblem column above, which this doesn't touch).
        if !r.mastered {
            if let Some(n) = r.owned_count {
                let suffix = format!(" ✓{n}");
                let name_w = Canvas::text_width(font, &truncated_label, FONT_PX);
                canvas.draw_text(font, &suffix, name_x + name_w, y as f32, FONT_PX, DIM);
            }
        }

        // Vaulted badge, in its own reserved column right before the plat value.
        if r.vaulted {
            canvas.draw_text(font, "VLT", vault_x, y as f32, FONT_PX, VAULTED);
        }

        let plat = r.plat.map(|p| format!("{p}p")).unwrap_or_else(|| "—".into());
        canvas.draw_text(font, &plat, plat_x, y as f32, FONT_PX, PLAT);
        y += LINE_H;
    }
    canvas
}

/// One row of the owned-relic guide panel.
#[derive(Debug, Clone)]
pub struct RelicRow {
    /// Relic label, e.g. "Axi A1".
    pub name: String,
    /// Owned count.
    pub count: u32,
    /// Number of distinct unmastered built primes this relic can drop.
    pub unmastered: u32,
    /// The first unmastered prime, shown as a preview (e.g. "Nidus Prime").
    pub top_reward: String,
    /// Lowest market sell price in platinum, if resolved.
    pub plat: Option<u32>,
}

/// Render the owned-relic guide: relics that can still drop something you haven't
/// mastered, each with its owned count, a preview of the unmastered reward(s), and
/// the relic's market price.
pub fn render_relic_panel(rows: &[RelicRow], font: &Font) -> Canvas {
    let n = rows.len().max(1) as i32;
    let height = (PAD * 2 + (n + 1) * LINE_H) as u32;
    let mut canvas = Canvas::new(WIDTH, height);
    canvas.fill_round_rect(0, 0, WIDTH, height, 12, BG);

    let mut y = PAD + 14;
    canvas.draw_text(font, "RELICS — UNMASTERED REWARDS", PAD as f32, y as f32, TITLE_PX, TITLE);
    y += LINE_H;

    let charw = font.metrics('0', FONT_PX).advance_width;
    let plat_x = WIDTH as f32 - PAD as f32 - 6.0 * charw; // "NNNNp"
    let reward_x = PAD as f32 + 13.0 * charw; // after "Requiem III x9"
    let reward_cols = ((plat_x - reward_x) / charw).floor() as usize;

    for r in rows {
        let name = format!("{}  x{}", r.name, r.count);
        canvas.draw_text(font, &name, PAD as f32, y as f32, FONT_PX, TEXT);

        // Preview the unmastered reward(s): first prime, "+N" if there are more.
        let extra = if r.unmastered > 1 {
            format!(" +{}", r.unmastered - 1)
        } else {
            String::new()
        };
        let summary = format!("{}{}", r.top_reward, extra);
        canvas.draw_text(font, &truncate(&summary, reward_cols), reward_x, y as f32, FONT_PX, DIM);

        let plat = r.plat.map(|p| format!("{p}p")).unwrap_or_else(|| "—".into());
        canvas.draw_text(font, &plat, plat_x, y as f32, FONT_PX, PLAT);
        y += LINE_H;
    }
    canvas
}

/// Live progress for an in-flight owned-relic scan, shown before enough
/// relics have cleared their trust bar to render a real [`render_relic_panel`]
/// guide — so the player sees the app react to opening the Relics screen
/// immediately, rather than nothing until the first confirmed relic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanProgress {
    /// Relics marked Seen this session (see ADR-0009).
    pub seen: usize,
    /// Relics with a Confirmed count this session (see ADR-0005).
    pub confirmed: usize,
}

/// Render a "scanning in progress" status panel: shown from the moment the
/// Relics screen is detected until the first real guide row is ready.
pub fn render_relic_scanning_panel(progress: ScanProgress, font: &Font) -> Canvas {
    let height = (PAD * 2 + 2 * LINE_H) as u32;
    let mut canvas = Canvas::new(WIDTH, height);
    canvas.fill_round_rect(0, 0, WIDTH, height, 12, BG);

    let mut y = PAD + 14;
    canvas.draw_text(font, "SCANNING VOID RELICS…", PAD as f32, y as f32, TITLE_PX, TITLE);
    y += LINE_H;

    let status = format!("{} seen · {} confirmed", progress.seen, progress.confirmed);
    canvas.draw_text(font, &status, PAD as f32, y as f32, FONT_PX, DIM);
    canvas
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_nonempty_panel() {
        let font = load_font().expect("a system monospace font");
        let ws = WorldState::default();
        let canvas = render_panel(&ws, &font, &FissureFilter::default(), false);
        assert_eq!(canvas.width, WIDTH);
        assert!(canvas.height > 0);
        // The background alone should make many pixels non-transparent.
        let opaque = canvas.buf.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert!(opaque > 100, "expected a visible panel background");
    }

    #[test]
    fn shows_placeholder_when_active_filter_matches_nothing() {
        let font = load_font().expect("a system monospace font");
        let mut ws = WorldState::default();
        ws.fissures.push(wf_data::worldstate::Fissure {
            node: "Hepit (Void)".to_string(),
            mission_type: "Capture".to_string(),
            tier: "Axi".to_string(),
            is_hard: false,
            is_storm: false,
            expiry: String::new(),
        });

        let no_filter = render_panel(&ws, &font, &FissureFilter::default(), false);
        let non_matching_filter = render_panel(
            &ws,
            &font,
            &FissureFilter {
                tiers: ["Neo".to_string()].into_iter().collect(),
                ..Default::default()
            },
            false,
        );
        assert_ne!(
            no_filter.buf, non_matching_filter.buf,
            "an active, non-matching filter should render a placeholder message"
        );
    }

    #[test]
    fn shows_placeholder_when_api_unreachable() {
        let font = load_font().expect("a system monospace font");
        let ws = WorldState::default();

        let reachable = render_panel(&ws, &font, &FissureFilter::default(), false);
        let unreachable = render_panel(&ws, &font, &FissureFilter::default(), true);
        assert_ne!(
            reachable.buf, unreachable.buf,
            "an unreachable API should render a placeholder message even with no filter set"
        );
    }

    #[test]
    fn renders_scanning_panel_with_progress() {
        let font = load_font().expect("a system monospace font");
        let canvas = render_relic_scanning_panel(ScanProgress { seen: 3, confirmed: 1 }, &font);
        assert_eq!(canvas.width, WIDTH);
        let opaque = canvas.buf.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert!(opaque > 100, "expected a visible panel background");
    }

    #[test]
    fn owned_count_suffix_renders_only_on_unmastered_rows_with_a_known_count() {
        // The panel's background fills the whole canvas opaque, so an
        // alpha-based "ink" count (as other tests here use for "is anything
        // drawn at all") can't distinguish text from bare background — text
        // only changes pixel *color*, not opacity. Compare raw buffers
        // instead: drawing (or skipping) the suffix must change (or not
        // change) the rendered bytes.
        let font = load_font().expect("a system monospace font");
        let row = |owned_count, mastered| RewardRow {
            name: "Ember Prime Systems".to_string(),
            plat: Some(10),
            best_pick: false,
            mastered,
            owned_count,
            vaulted: false,
            wishlisted: false,
        };

        // Drawing the "✓3" suffix changes the rendered pixels versus the same
        // unmastered row with no owned count at all.
        let unmastered_with_count = render_reward_panel(&[row(Some(3), false)], &font);
        let unmastered_without_count = render_reward_panel(&[row(None, false)], &font);
        assert_ne!(unmastered_with_count.buf, unmastered_without_count.buf);

        // A mastered row never renders the suffix, even with a known count —
        // it must render identically to the same mastered row with no count.
        let mastered_with_count = render_reward_panel(&[row(Some(3), true)], &font);
        let mastered_without_count = render_reward_panel(&[row(None, true)], &font);
        assert_eq!(mastered_with_count.buf, mastered_without_count.buf);
    }

    #[test]
    fn row_marker_mastery_wins_over_wishlisted() {
        let row = |mastered, wishlisted| RewardRow {
            name: "Ember Prime Systems".to_string(),
            plat: Some(10),
            best_pick: false,
            mastered,
            owned_count: None,
            vaulted: false,
            wishlisted,
        };

        assert_eq!(row_marker(&row(false, false)), RowMarker::None);
        assert_eq!(row_marker(&row(false, true)), RowMarker::Wishlist);
        assert_eq!(row_marker(&row(true, false)), RowMarker::Mastery);
        // Both true is the mutual-exclusivity case: mastery wins.
        assert_eq!(row_marker(&row(true, true)), RowMarker::Mastery);
    }

    #[test]
    fn wishlist_star_renders_only_on_unmastered_rows_and_mastery_wins_if_both() {
        let font = load_font().expect("a system monospace font");
        let row = |mastered, wishlisted| RewardRow {
            name: "Ember Prime Systems".to_string(),
            plat: Some(10),
            best_pick: false,
            mastered,
            owned_count: None,
            vaulted: false,
            wishlisted,
        };

        // Wishlisting an unmastered row draws the star, changing the pixels
        // versus the same row with no wishlist marker at all.
        let unmastered_wishlisted = render_reward_panel(&[row(false, true)], &font);
        let unmastered_plain = render_reward_panel(&[row(false, false)], &font);
        assert_ne!(unmastered_wishlisted.buf, unmastered_plain.buf);

        // A mastered-and-wishlisted row renders identically to a mastered,
        // not-wishlisted row — the mastery emblem wins the shared column.
        let mastered_wishlisted = render_reward_panel(&[row(true, true)], &font);
        let mastered_plain = render_reward_panel(&[row(true, false)], &font);
        assert_eq!(mastered_wishlisted.buf, mastered_plain.buf);
    }

    #[test]
    fn truncate_helper() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("ab", 4), "ab");
    }
}

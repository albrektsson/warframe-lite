//! Screen regions of the reward names on the Void Fissure reward screen.
//!
//! The reward cards are **centred on the screen centre** with a fixed pitch, and
//! the number of cards varies (2–4, depending on how many squadmates cracked a
//! relic). Rather than assume four fixed slots, we scan a superset of candidate
//! centres spaced at half the pitch — the union of the 2/3/4-card layouts — and
//! keep whichever ones actually OCR to an item (see `select_rewards`). Long names
//! wrap to two lines, so each crop is tall enough for two lines and is OCR'd as a
//! block.
//!
//! Calibrated against captured 3440×1440 reward screens (both a 4-reward and a
//! 3-reward screen), and verified against a captured 2560×1440 4-reward screen
//! (see AGENT.md's "Environment specifics" for the recalibration process). The
//! panel scales with the capture's **height**, not its width, and stays
//! centred on the capture's actual screen centre rather than a width-scaled
//! position.

/// A rectangle in screen/window pixels. Re-exported from `wf_ocr::gridscan`, which
/// now owns the grid/slot/frame concepts shared with the Inventory/Sell
/// screen scanner (see [`wf_ocr::gridscan`]'s docs).
pub use wf_ocr::gridscan::Rect;

/// Centred-layout parameters at a reference resolution.
#[derive(Debug, Clone)]
pub struct RewardRegions {
    pub ref_width: u32,
    pub ref_height: u32,
    /// Horizontal screen centre (cards are centred here).
    pub center_x: u32,
    /// Distance between adjacent card centres.
    pub pitch: u32,
    /// Top of the name crop.
    pub name_y: u32,
    /// Height of the name crop (tall enough for a two-line name).
    pub name_h: u32,
    /// Width of the name crop.
    pub name_w: u32,
}

impl RewardRegions {
    /// Default calibration, measured on 3440×1440 reward screens.
    pub fn default_calibration() -> Self {
        Self {
            ref_width: 3440,
            ref_height: 1440,
            center_x: 1708,
            pitch: 316,
            name_y: 555,
            name_h: 88,
            name_w: 330,
        }
    }

    /// Candidate name rectangles for an actual `width`×`height` capture.
    ///
    /// Seven centres spaced at `pitch/2` around the screen centre — the union of
    /// the 2-, 3- and 4-card layouts. Even-indexed centres are the 4-card slots;
    /// odd-indexed centres are the 3-card slots.
    ///
    /// All magnitudes (pitch, name size) scale with `height` — the panel keeps
    /// its on-screen size relative to vertical resolution regardless of aspect
    /// ratio, and stays centred on the capture's actual horizontal centre
    /// (offset by the reference calibration's own centre bias, scaled the same
    /// way) rather than a width-scaled `center_x`.
    pub fn candidate_slots(&self, width: u32, height: u32) -> Vec<Rect> {
        let sy = height as f32 / self.ref_height as f32;
        let center_bias = self.ref_width as f32 / 2.0 - self.center_x as f32;
        let cx = width as f32 / 2.0 - center_bias * sy;
        let half = self.pitch as f32 * sy / 2.0;
        let w = (self.name_w as f32 * sy).round() as u32;
        let h = (self.name_h as f32 * sy).round() as u32;
        let y = (self.name_y as f32 * sy).round() as u32;

        (0..7)
            .map(|i| {
                let center = cx + (i as f32 - 3.0) * half;
                let x = (center - w as f32 / 2.0).max(0.0).round() as u32;
                Rect { x, y, w, h }
            })
            .collect()
    }
}

/// The name + count-badge rectangles for one relic card in the Void Relics grid.
#[derive(Debug, Clone, Copy)]
pub struct RelicSlot {
    /// The relic name text, e.g. "Neo T2 Relic".
    pub name: Rect,
    /// The owned-count badge, e.g. "x62". `None` if this card is scrolled so far
    /// that its badge is out of view, which isn't the same as having no badge.
    pub count: Option<Rect>,
    /// Search window for the "unowned" eye icon (present only on relics the
    /// player does *not* own). A match here means the card should be skipped.
    pub eye: Rect,
}

impl From<RelicSlot> for wf_ocr::gridscan::Slot {
    fn from(s: RelicSlot) -> Self {
        wf_ocr::gridscan::Slot { name: s.name, badge: s.count, ownership: Some(s.eye) }
    }
}

/// The Void **Relics/Refinement** inventory grid: a regular grid of cards, each
/// with an `xNN` count badge (top-left) and the relic name below the orb.
/// Calibrated against a captured 3440×1440 Relics screen.
#[derive(Debug, Clone)]
pub struct RelicGridRegions {
    pub ref_width: u32,
    pub ref_height: u32,
    pub cols: u32,
    pub rows: u32,
    /// Where the scrolling list begins: cards are cut off above this y.
    pub list_top: u32,
    /// Centre x of the first column.
    pub col0_cx: u32,
    /// Distance between adjacent column centres.
    pub col_pitch: u32,
    /// Centre y of the first row's name text.
    pub name_cy0: u32,
    /// Distance between adjacent row name centres.
    pub row_pitch: u32,
    pub name_w: u32,
    pub name_h: u32,
    /// Count-badge centre offset from the card's (column centre, name centre).
    pub count_dx: i32,
    pub count_dy: i32,
    pub count_w: u32,
    pub count_h: u32,
    /// "Unowned" eye-icon search window centre offset from the card centre, and
    /// its size (larger than the icon, to tolerate column-pitch drift).
    pub eye_dx: i32,
    pub eye_dy: i32,
    pub eye_w: u32,
    pub eye_h: u32,
}

impl RelicGridRegions {
    /// Default calibration, measured on 3440×1440 Relics screens (8 columns):
    /// name text centres 281.6px apart across and 270.3px down.
    pub fn default_calibration() -> Self {
        Self {
            ref_width: 3440,
            ref_height: 1440,
            cols: 8,
            list_top: 257,
            col0_cx: 241,
            col_pitch: 282,
            // Phase-tiling anchor: the first name band near the top of the grid.
            // With continuous scroll the real rows sit at an arbitrary sub-pitch
            // offset from here, so absolute placement matters far less than the
            // dense `row_phases` sampling that tiles a whole `row_pitch` (below).
            name_cy0: 350,
            row_pitch: 270,
            name_w: 250,
            // Tall enough for a two-line name: a refined relic wraps its
            // "[Radiant]"/"[Exceptional]"/… suffix onto a second line, and the
            // suffix is the *only* thing distinguishing it from the Intact card —
            // so the name crop must capture both lines (OCR'd as a block).
            name_h: 84,
            // Measured against the reference capture: the "xN" badge sits at the
            // card's top-left, ~79px left of and ~180px above the name centre.
            count_dx: -79,
            count_dy: -180,
            count_w: 120,
            count_h: 48,
            eye_dx: -70,
            eye_dy: -65,
            eye_w: 100,
            eye_h: 62,
            // Six rows covers the visible grid from `name_cy0` to the bottom at
            // the reference height. The Relics list scrolls *continuously*, so
            // the caller picks the single best-aligned vertical phase per frame
            // (see `scan_relic_grid`) rather than baking one fixed offset in.
            rows: 6,
        }
    }

    /// The in-mission relic picker: the same cards in the same places, but only
    /// 7 columns. An 8th would land on the rewards panel to their right, whose
    /// text pulls the phase alignment off the cards (issue #124).
    pub fn picker_calibration() -> Self {
        Self { cols: 7, ..Self::default_calibration() }
    }

    /// Name + count + eye rectangles for every visible card at one vertical
    /// **phase**, scaled to an actual `width`×`height` capture. `phase` in
    /// `0.0..1.0` shifts every row down by that fraction of a `row_pitch`: the
    /// Relics list scrolls continuously, so the real rows sit at an arbitrary
    /// sub-pitch offset the caller finds per frame (see `scan_relic_grid`, which
    /// scores a handful of phases by ink coverage and keeps the best-aligned
    /// one). Rectangles that fall outside the frame are clamped; slots that land
    /// on empty space or artwork are dropped by the caller.
    pub fn slots(&self, width: u32, height: u32, phase: f32) -> Vec<RelicSlot> {
        let sx = width as f32 / self.ref_width as f32;
        let sy = height as f32 / self.ref_height as f32;
        let rect_centered = |cx: f32, cy: f32, w: f32, h: f32| Rect {
            x: (cx - w / 2.0).max(0.0).round() as u32,
            y: (cy - h / 2.0).max(0.0).round() as u32,
            w: w.round() as u32,
            h: h.round() as u32,
        };
        let phase_off = self.row_pitch as f32 * phase;
        let mut out = Vec::with_capacity((self.cols * self.rows) as usize);
        for row in 0..self.rows {
            for col in 0..self.cols {
                let cx = (self.col0_cx + col * self.col_pitch) as f32 * sx;
                let ncy = (self.name_cy0 as f32 + phase_off + (row * self.row_pitch) as f32) * sy;
                let name = rect_centered(cx, ncy, self.name_w as f32 * sx, self.name_h as f32 * sy);
                let count = rect_centered(
                    cx + self.count_dx as f32 * sx,
                    ncy + self.count_dy as f32 * sy,
                    self.count_w as f32 * sx,
                    self.count_h as f32 * sy,
                );
                // The text is about half as tall as its crop.
                let text_top = ncy + (self.count_dy as f32 - self.count_h as f32 / 4.0) * sy;
                let count = (text_top >= self.list_top as f32 * sy).then_some(count);
                let eye = rect_centered(
                    cx + self.eye_dx as f32 * sx,
                    ncy + self.eye_dy as f32 * sy,
                    self.eye_w as f32 * sx,
                    self.eye_h as f32 * sy,
                );
                out.push(RelicSlot { name, count, eye });
            }
        }
        out
    }
}

/// The name + count-badge rectangles for one card in the Inventory/Sell
/// screen's Prime Parts grid. No eye-icon equivalent: this screen never lists
/// a 0-owned item (issue #37's region-calibration research, resolving #32).
#[derive(Debug, Clone, Copy)]
pub struct InventorySlot {
    /// The item name text, e.g. "Ember Prime Systems".
    pub name: Rect,
    /// The owned-count badge: a checkmark icon + bare digit run (e.g. "✓4"),
    /// distinct from the Void Relics grid's `xNN` text badge.
    pub count: Rect,
}

impl From<InventorySlot> for wf_ocr::gridscan::Slot {
    fn from(s: InventorySlot) -> Self {
        wf_ocr::gridscan::Slot { name: s.name, badge: Some(s.count), ownership: None }
    }
}

/// The Inventory/Sell screen's **Prime Parts** tab grid: a regular grid of
/// cards, each with a `✓N` owned-count badge and the item name below.
///
/// Confirmed against three real 3440×1440 captures (issue #37's
/// region-calibration research, resolving #32): `col_pitch`/`row_pitch` match
/// [`RelicGridRegions`]'s exactly (283px — visibly the same underlying
/// card-grid UI component the game reuses across screens), this screen shows
/// 9 columns rather than 8, and the badge sits roughly 148px left of and
/// 195px above the name centre (vs. the relic grid's (-79, -180) — this
/// badge sits flush in the card's top-left corner rather than more inset).
/// The scroll behavior is the same continuous, phase-drifting kind Void
/// Relics has, so [`InventoryGridRegions::slots`] takes the same per-frame
/// `phase` parameter [`RelicGridRegions::slots`] does.
///
/// **`col0_cx`, `name_cy0`, `name_w`/`name_h`, `count_h`, and `count_w` are
/// not yet independently measured** — the three real captures pinned pitch,
/// column count, and badge offset, but not these absolute placements/sizes.
/// `col0_cx`/`name_cy0`/`name_w`/`name_h`/`count_h` default to the closest
/// available reference (`RelicGridRegions`'s own values, since both screens
/// visibly share one grid component). `count_w` is the one exception: it's
/// deliberately narrower (90 vs. the relic grid's 120) since this screen's
/// badge is a checkmark icon + bare digit run, not `xNN` text — still an
/// unmeasured guess, just not carried over verbatim. All of the above should
/// be corrected against a live capture — see `wf-lite inventory-grid-file`.
#[derive(Debug, Clone)]
pub struct InventoryGridRegions {
    pub ref_width: u32,
    pub ref_height: u32,
    pub cols: u32,
    pub rows: u32,
    pub col0_cx: u32,
    pub col_pitch: u32,
    pub name_cy0: u32,
    pub row_pitch: u32,
    pub name_w: u32,
    pub name_h: u32,
    pub count_dx: i32,
    pub count_dy: i32,
    pub count_w: u32,
    pub count_h: u32,
}

impl InventoryGridRegions {
    /// Default calibration, measured on 3440×1440 Inventory/Sell (Prime
    /// Parts tab) screens (9 columns) — see the struct docs for which
    /// constants are confirmed vs. carried over from [`RelicGridRegions`] as
    /// a starting estimate.
    pub fn default_calibration() -> Self {
        Self {
            ref_width: 3440,
            ref_height: 1440,
            cols: 9,
            col0_cx: 238,
            col_pitch: 283,
            name_cy0: 350,
            row_pitch: 283,
            name_w: 250,
            name_h: 84,
            // Measured: the "✓N" badge sits at the card's top-left, ~148px
            // left of and ~195px above the name centre.
            count_dx: -148,
            count_dy: -195,
            count_w: 90,
            count_h: 48,
            rows: 6,
        }
    }

    /// Name + count rectangles for every visible card at one vertical
    /// **phase** — see [`RelicGridRegions::slots`], whose scroll-phase
    /// contract this mirrors exactly (same UI component, same continuous
    /// scroll behavior).
    pub fn slots(&self, width: u32, height: u32, phase: f32) -> Vec<InventorySlot> {
        let sx = width as f32 / self.ref_width as f32;
        let sy = height as f32 / self.ref_height as f32;
        let rect_centered = |cx: f32, cy: f32, w: f32, h: f32| Rect {
            x: (cx - w / 2.0).max(0.0).round() as u32,
            y: (cy - h / 2.0).max(0.0).round() as u32,
            w: w.round() as u32,
            h: h.round() as u32,
        };
        let phase_off = self.row_pitch as f32 * phase;
        let mut out = Vec::with_capacity((self.cols * self.rows) as usize);
        for row in 0..self.rows {
            for col in 0..self.cols {
                let cx = (self.col0_cx + col * self.col_pitch) as f32 * sx;
                let ncy = (self.name_cy0 as f32 + phase_off + (row * self.row_pitch) as f32) * sy;
                let name = rect_centered(cx, ncy, self.name_w as f32 * sx, self.name_h as f32 * sy);
                let count = rect_centered(
                    cx + self.count_dx as f32 * sx,
                    ncy + self.count_dy as f32 * sy,
                    self.count_w as f32 * sx,
                    self.count_h as f32 * sy,
                );
                out.push(InventorySlot { name, count });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_grid_slots_cover_the_grid() {
        let g = InventoryGridRegions::default_calibration();
        let slots = g.slots(3440, 1440, 0.0);
        assert_eq!(slots.len(), (g.cols * g.rows) as usize);
        let n0 = slots[0].name;
        assert_eq!(n0.x + n0.w / 2, g.col0_cx);
        assert_eq!(n0.y + n0.h / 2, g.name_cy0);
        // Badge sits up-and-left of the name, like the relic grid's.
        let c0 = slots[0].count;
        assert!((c0.x + c0.w / 2) < g.col0_cx && (c0.y + c0.h / 2) < g.name_cy0);
        // Nine columns (vs. the relic grid's 8).
        assert_eq!(g.cols, 9);
    }

    #[test]
    fn inventory_grid_phase_shifts_rows_the_same_way_as_the_relic_grid() {
        let g = InventoryGridRegions::default_calibration();
        let base = g.slots(3440, 1440, 0.0);
        let shifted = g.slots(3440, 1440, 1.0 / 3.0);
        let expected = g.row_pitch / 3;
        assert!(
            (shifted[0].name.y as i32 - base[0].name.y as i32 - expected as i32).abs() <= 1
        );
    }

    #[test]
    fn relic_grid_slots_cover_the_grid() {
        let g = RelicGridRegions::default_calibration();
        let slots = g.slots(3440, 1440, 0.0);
        assert_eq!(slots.len(), (g.cols * g.rows) as usize);
        // At phase 0 the first card's name is centred on (col0_cx, name_cy0).
        let n0 = slots[0].name;
        assert_eq!(n0.x + n0.w / 2, g.col0_cx);
        assert_eq!(n0.y + n0.h / 2, g.name_cy0);
        // Count badge sits up-and-left of the name; this row's is out of view.
        assert!(slots[0].count.is_none());
        let n0 = slots[g.cols as usize].name;
        let c0 = slots[g.cols as usize].count.expect("in view");
        assert!((c0.x + c0.w / 2) < g.col0_cx && (c0.y + c0.h / 2) < n0.y);
        // Second column is one pitch right.
        assert_eq!(slots[1].name.x + slots[1].name.w / 2, 241 + 282);
    }

    #[test]
    fn picker_slots_are_the_relic_grids_without_its_last_column() {
        let names = |g: RelicGridRegions| -> Vec<Rect> {
            g.slots(3440, 1440, 0.25).into_iter().map(|s| s.name).collect()
        };
        let mut expected = names(RelicGridRegions::default_calibration());
        let mut column = 0..;
        expected.retain(|_| column.next().unwrap() % 8 != 7);
        assert_eq!(names(RelicGridRegions::picker_calibration()), expected);
    }

    #[test]
    fn a_vertical_phase_shifts_rows_down_by_a_pitch_fraction() {
        let g = RelicGridRegions::default_calibration();
        let base = g.slots(3440, 1440, 0.0);
        let shifted = g.slots(3440, 1440, 1.0 / 3.0);
        // Phase 1/3 pushes row 0's name a third of a row_pitch below phase 0's —
        // an intermediate scroll offset phase 0 alone wouldn't catch.
        let expected = g.row_pitch / 3;
        assert!(
            (shifted[0].name.y as i32 - base[0].name.y as i32 - expected as i32).abs() <= 1,
            "shifted y={}, base y={}, expected offset={expected}",
            shifted[0].name.y,
            base[0].name.y
        );
        // Columns are unaffected by the vertical phase.
        assert_eq!(shifted[0].name.x, base[0].name.x);
    }

    #[test]
    fn produces_seven_centered_slots() {
        let r = RewardRegions::default_calibration();
        let slots = r.candidate_slots(3440, 1440);
        assert_eq!(slots.len(), 7);
        // Middle slot (index 3) is centred on the screen centre.
        let mid = &slots[3];
        assert_eq!(mid.x + mid.w / 2, 1708);
        // Even slots are the 4-card centres (~1234 and ~2182 at the ends).
        assert!((slots[0].x as i32 + slots[0].w as i32 / 2 - 1234).abs() <= 1);
        assert!((slots[6].x as i32 + slots[6].w as i32 / 2 - 2182).abs() <= 1);
    }

    #[test]
    fn scales_with_resolution() {
        let r = RewardRegions::default_calibration();
        let slots = r.candidate_slots(1720, 720); // half
        assert_eq!(slots[3].x + slots[3].w / 2, 854); // 1708/2
    }

    #[test]
    fn scales_with_height_not_width_on_a_narrower_aspect_ratio() {
        // Pinned against a real captured 2560x1440 4-reward screen (AGENT.md).
        let r = RewardRegions::default_calibration();
        let slots = r.candidate_slots(2560, 1440);
        let mid = &slots[3];
        assert_eq!(mid.x + mid.w / 2, 1268); // 2560/2 - (3440/2 - 1708)
        assert_eq!(slots[0].x + slots[0].w / 2, 794);
        assert_eq!(slots[6].x + slots[6].w / 2, 1742);
        assert_eq!(mid.w, 330); // unscaled: same height as the reference
        assert_eq!(mid.h, 88);
    }
}

# Void Relics grid: per-frame phase anchoring, not a fixed row offset

The Void Relics grid scanner locates each card's name and count badge from a
measured card geometry (column pitch, row pitch, badge offset) plus a **vertical
phase chosen per frame**: the list scrolls continuously, so before OCR we score
a handful of candidate row offsets by cheap ink analysis — with no OCR — and keep
the one whose name band best lands on real text, then OCR only that single phase.

## Context

The original calibration used one fixed row offset (`name_cy0`) and, to cope
with scroll, an option to OCR several interleaved phases per frame. Measured
against real captures both failed: the fixed offset landed the name crop *on the
orb* (0 cards resolved), and OCR-ing 7 phases to cover the scroll cost minutes
per frame. The name band and the `xN` count badge are ~180px apart and both are
"text", so a naive coverage score also locks onto the badge row instead of the
name row.

## What we do

- **Measured, mostly-fixed geometry.** Card pitch and the name/badge offsets are
  measured from reference 3440×1440 captures. Refined relics wrap their
  `[Radiant]`/`[Exceptional]`/… suffix onto a second line, so the name crop is
  tall enough for two lines and is OCR'd as a block — the suffix is the only
  thing distinguishing a refined card from its Intact twin.
- **Phase alignment by ink, then one OCR pass.** `best_grid_phase` scores ~12
  candidate offsets by how many name crops look like a *name line* — text-band
  ink coverage **and** horizontal spread across the crop. The spread test is what
  separates a wide name from the narrow `xN` badge above it. Scoring uses pixel
  counting only (no upscaling, no Tesseract); OCR then runs on just the winning
  phase, restoring roughly single-pass cost.
- **Cheap text-vs-artwork gate.** Even at the aligned phase, columns that land on
  orb artwork or empty cells are skipped by the same coverage gate before paying
  for an OCR call.

## Consequences

- Reliable on the reference 3440×1440 resolution (0 → ~all visible cards, with
  correct counts and refinements); the cross-frame vote (ADR-0005) absorbs the
  residual per-frame OCR noise.
- **Non-native resolutions are not yet solved.** A windowed 2301×906 capture
  showed the card pitch is ~fixed in pixels (not scaled to resolution) while the
  grid *origin* shifts — so the current resolution-scaling of the geometry is
  wrong off-native. Deriving the true scaling law needs more labelled captures at
  known resolutions (2560×1440, 1920×1080); until then, off-native captures may
  align poorly.
- A single scan is OCR-bound (~dozens of Tesseract subprocess spawns). Acceptable
  because the loop re-scans while the player browses and the vote accumulates,
  but linking libtesseract or lowering the upscale is the obvious later win.

## Scope

**Updated by issue #37** (Prime Part owned-count scanning via the
Inventory/Sell screen), which built the "forthcoming" reuse this ADR
anticipated: the phase-anchoring idea itself (`best_phase`, `scan_grid`,
`dedupe_frame` — originally `best_grid_phase`/`scan_relic_grid`/
`dedupe_frame` in `src/main.rs`) turned out to be screen-agnostic *machinery*,
not just an OCR primitive, so it was extracted into its own crate,
**`wf-gridscan`**, rather than folded into `wf-ocr`. `wf-ocr` stays scoped to
OCR primitives proper (`looks_like_text`, `looks_like_name_line`, `is_blank`,
`parse_badge`); `wf-gridscan` is where the grid/slot/frame/observation
concepts live, configured per screen via a `GridConfig` of closures (name
resolution, badge geometry, an optional ownership-signal fn). Only the card
geometry (`RelicGridRegions`/`InventoryGridRegions`) and the eye-icon
ownership signal (relic-specific; the Inventory/Sell screen has none) stay
outside `wf-gridscan`, in `wf-relic` and `src/main.rs` respectively.

**Extended by issue #38**, one level up from a single frame's scan: the
deadline/idle/cadence bookkeeping wrapped around each screen's scan cycle
(`relic_scan_loop`/`inventory_scan_loop` in `src/main.rs`) was also a
line-for-line duplicate, so it moved into `wf-gridscan` too, as
`scan_loop::run_scan_loop` plus a `ScanLoopBody` trait (`activate`/
`deactivate`/`tick`) each screen implements, and a `confirm_once` helper for
the shared "tally votes, apply once confirmed this session" pattern. What
stays screen-specific — captured behind `ScanLoopBody::tick` — is each
screen's own confirmed-observation handling: the relic scanner's Seen tier
(ADR-0009) on top of the shared tally/agreement bookkeeping, which the
simpler Inventory/Sell scanner doesn't need.

**Revised by issue #124**, from the first captures of the in-mission relic
picker. The row pitch was wrong (283px; both relic screens measure 270px), which
blurred the count of name-like crops enough to hide a flaw in it: with the right
pitch, relic orbs line up as regularly as names do and tie with them. For grids
whose names are single lines (`GridConfig::name_line_height`), the phase is now
the one whose crops keep their ink within one line's height near the centre, and
is then corrected by where that line actually sits. That is exact to about a
pixel instead of the nearest of 12 samples. The Inventory/Sell grid keeps the
old scoring until there is a capture to check it against.

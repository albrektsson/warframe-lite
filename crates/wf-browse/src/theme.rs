//! The app's look: colors, egui style and font size.

use crate::*;

/// Accent color for selection/hover/active widget state — a muted teal,
/// distinct from both egui's default blue and Warframe's own UI palette.
pub(crate) const ACCENT: egui::Color32 = egui::Color32::from_rgb(64, 176, 174);

/// Mastered-status color.
pub(crate) const MASTERED_COLOR: egui::Color32 = egui::Color32::from_rgb(120, 200, 140);

/// Unmastered-status color: muted, not alarming — there's nothing wrong with
/// an unmastered prime, it's just the thing being tracked.
pub(crate) const UNMASTERED_COLOR: egui::Color32 = egui::Color32::from_gray(150);

/// Negative-signal color: a Riven curse line, or (via [`verdict_color`]) a
/// "likely dissolve" Verdict — an actionable negative, distinct from
/// [`UNMASTERED_COLOR`]'s neutral abstain. Was previously an inline literal
/// only `verdict_color` used; promoted to a named constant so the Rivens
/// tab's per-stat coloring reuses the exact same red instead of drifting.
pub(crate) const NEGATIVE_COLOR: egui::Color32 = egui::Color32::from_rgb(210, 100, 90);

/// Warframe's own reward-rarity colors, reused so the Farm tab reads the same
/// way the in-game reward screen does.
pub(crate) const RARITY_COMMON_COLOR: egui::Color32 = egui::Color32::from_gray(210);

pub(crate) const RARITY_UNCOMMON_COLOR: egui::Color32 = egui::Color32::from_rgb(90, 165, 230);

pub(crate) const RARITY_RARE_COLOR: egui::Color32 = egui::Color32::from_rgb(230, 190, 60);

/// Apply a clean, dark, teal-accented theme, then `font_scale` on top of it.
/// Scoped to `wf-browse` only — the default egui look is serviceable but
/// visually flat, so this tightens spacing, rounds panels/widgets, and gives
/// interactive/selected elements a consistent accent color instead of egui's
/// default blue. Keeps egui's default fonts (see [`apply_font_scale`] for
/// why only their size, not the family, is user-configurable).
pub(crate) fn apply_theme(ctx: &egui::Context, font_scale: f32) {
    // Always dark, regardless of the system preference — this is a deliberate
    // app-wide look, not a system-theme follow.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, style_theme);
    apply_font_scale(ctx, font_scale);
}

/// Scale every egui text style's font size by `font_scale` off of egui's own
/// defaults (`1.0` = unscaled) — called once at launch and again live on
/// every `Self::home_overview_tab` UI-text-size slider frame, so dragging it
/// previews immediately instead of waiting for a restart. Only size is
/// user-configurable, not family: egui only bundles one proportional face
/// (Ubuntu-Light) and one monospace face (Hack) itself, and offering a real
/// typeface picker would mean sourcing, licensing, and bundling additional
/// font files as new repo assets — out of scope for now.
pub(crate) fn apply_font_scale(ctx: &egui::Context, font_scale: f32) {
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles = egui::style::default_text_styles()
            .into_iter()
            .map(|(text_style, mut font_id)| {
                font_id.size *= font_scale;
                (text_style, font_id)
            })
            .collect();
    });
}

pub(crate) fn style_theme(style: &mut egui::Style) {
    let visuals = &mut style.visuals;
    *visuals = egui::Visuals::dark();
    visuals.panel_fill = egui::Color32::from_rgb(24, 26, 28);
    visuals.window_fill = egui::Color32::from_rgb(24, 26, 28);
    visuals.extreme_bg_color = egui::Color32::from_rgb(18, 19, 21);
    visuals.faint_bg_color = egui::Color32::from_rgb(31, 33, 36);

    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke.color = egui::Color32::from_rgb(10, 12, 12);
    visuals.hyperlink_color = ACCENT;
    visuals.widgets.hovered.bg_stroke.color = ACCENT;
    visuals.widgets.hovered.fg_stroke.color = ACCENT;
    visuals.widgets.active.bg_stroke.color = ACCENT;
    visuals.widgets.active.fg_stroke.color = ACCENT;
    visuals.widgets.open.bg_stroke.color = ACCENT;

    let widget_rounding = egui::CornerRadius::same(6);
    visuals.widgets.noninteractive.corner_radius = widget_rounding;
    visuals.widgets.inactive.corner_radius = widget_rounding;
    visuals.widgets.hovered.corner_radius = widget_rounding;
    visuals.widgets.active.corner_radius = widget_rounding;
    visuals.widgets.open.corner_radius = widget_rounding;
    visuals.window_corner_radius = egui::CornerRadius::same(8);
    visuals.menu_corner_radius = egui::CornerRadius::same(6);

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);

    // egui's default scroll style floats the scrollbar over the content
    // (zero allocated width), so a scrolled tab's rightmost text sits right
    // under the bar and gets visually clipped by it. Solid reserves real
    // space for the bar instead, at the cost of a few px of content width.
    style.spacing.scroll = egui::style::ScrollStyle::solid();
}

/// Warframe's own in-game reward-rarity color for a drop-table rarity string.
pub(crate) fn rarity_color(rarity: &str) -> egui::Color32 {
    match rarity.to_ascii_lowercase().as_str() {
        "rare" => RARITY_RARE_COLOR,
        "uncommon" => RARITY_UNCOMMON_COLOR,
        _ => RARITY_COMMON_COLOR,
    }
}

/// Colour for stale (past [`wf_relic::STALE_AFTER`]) freshness text.
pub(crate) const STALE_COLOR: egui::Color32 = egui::Color32::from_rgb(0xD8, 0x8A, 0x00);

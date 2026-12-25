//! The Home tab's Placement page: drag a mock panel to place the overlay, with
//! a running overlay previewing it live.

use crate::*;

/// Below this distance from an axis's center, the drag-to-place box is
/// locked exactly centered on that axis — see [`BrowseApp::drag_to_place`].
/// Widened from the `/prototype`-validated 10px after live-testing the real
/// widget: the anchor *label* (and thus which anchor the box will commit
/// to) flips as soon as a drag crosses this radius, well before the
/// rendered box has visually moved far from center — a 10px radius made
/// that flip feel like an immediate jump to a corner anchor even though the
/// pixel position itself stayed continuous. 20px gives a comfort zone that
/// actually matches normal mouse precision.
pub(crate) const PLACE_LOCK_RADIUS: f32 = 20.0;

/// Beyond this distance, the box tracks the cursor exactly on that axis.
/// Between [`PLACE_LOCK_RADIUS`] and this, it eases between the two (see
/// [`magnetic_axis`]) — the *position* never jumps (settled via
/// `/prototype` on issue #85), but a live-tested build revealed a second,
/// subtler issue a plain linear blend leaves: it matches position at both
/// boundaries but not velocity, so the box visibly goes from moving to
/// completely frozen right at the lock radius — which reads as "it just
/// snapped to center" even though no pixel ever jumped. A smoothstep ease
/// fixes that by matching slope (not just position) at both ends. Widened
/// alongside `PLACE_LOCK_RADIUS` — see its docs.
pub(crate) const PLACE_CAPTURE_RADIUS: f32 = 90.0;

/// Size of the mock overlay-panel rectangle in [`BrowseApp::drag_to_place`].
pub(crate) const PLACE_BOX_SIZE: egui::Vec2 = egui::Vec2::new(110.0, 66.0);

/// Which screen edge(s) an anchor string pins to: `(left, right, top,
/// bottom)`. An axis with neither flag set centers on that axis — the only
/// state [`magnetic_axis`] can't just track the cursor for.
pub(crate) fn edges_for(anchor: &str) -> (bool, bool, bool, bool) {
    match anchor {
        "top-left" => (true, false, true, false),
        "top-right" => (false, true, true, false),
        "bottom-left" => (true, false, false, true),
        "bottom-right" => (false, true, false, true),
        "top" => (false, false, true, false),
        "bottom" => (false, false, false, true),
        "left" => (true, false, false, false),
        "right" => (false, true, false, false),
        _ => (false, false, false, false), // center
    }
}

/// One axis's pin state: which screen edge (if any) the drag-to-place box
/// is currently flush against on that axis.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AxisPin {
    Neg, // left/top edge
    Pos, // right/bottom edge
    Centered,
}

/// Where the drag-to-place box's top-left corner sits on one axis, and
/// which state that implies, purely as a function of the raw dragged
/// corner position on that axis. A pinned edge's margin is an exact
/// inverse of the drag position, so it always renders at literally the raw
/// cursor position — nothing to correct, ever. The only state that can't
/// just track the cursor is "centered" (the real overlay's un-pinned axis
/// forces to a fixed value, independent of where it was dragged), so a
/// magnetic well around each axis's center eases between raw tracking and
/// the locked-center value. The ease matches both position *and slope* at
/// its two boundaries (a smoothstep, not a linear blend) — matching only
/// position leaves a velocity kink at the lock radius where the box goes
/// from moving to instantly frozen, which reads as a snap even though the
/// position itself never jumps.
pub(crate) fn magnetic_axis(raw: f32, screen_lo: f32, screen_hi: f32, box_dim: f32) -> (f32, AxisPin) {
    let raw = raw.clamp(screen_lo, screen_hi - box_dim);
    let center = screen_lo + (screen_hi - screen_lo - box_dim) / 2.0;
    let d = raw - center;
    let ad = d.abs();

    let value = if ad <= PLACE_LOCK_RADIUS {
        center
    } else if ad < PLACE_CAPTURE_RADIUS {
        let t = (ad - PLACE_LOCK_RADIUS) / (PLACE_CAPTURE_RADIUS - PLACE_LOCK_RADIUS);
        // Smoothstep, not a plain lerp: its derivative is 0 at t=0 and t=1,
        // matching the flat "locked" region's zero slope and the outer
        // "raw tracking" region's unit slope respectively — a linear `t`
        // matches position at both boundaries but not velocity, which is
        // what read as a snap (see this constant's docs).
        let eased = t * t * (3.0 - 2.0 * t);
        center + d * eased
    } else {
        raw
    };

    let pin = if ad <= PLACE_LOCK_RADIUS {
        AxisPin::Centered
    } else if d < 0.0 {
        AxisPin::Neg
    } else {
        AxisPin::Pos
    };

    (value, pin)
}

/// Combine independent x/y pin states into one of the 9 anchor strings
/// `wf_overlay::layer::Placement::parse` understands.
pub(crate) fn anchor_for(x_pin: AxisPin, y_pin: AxisPin) -> &'static str {
    use AxisPin::*;
    match (x_pin, y_pin) {
        (Neg, Neg) => "top-left",
        (Pos, Neg) => "top-right",
        (Neg, Pos) => "bottom-left",
        (Pos, Pos) => "bottom-right",
        (Centered, Neg) => "top",
        (Centered, Pos) => "bottom",
        (Neg, Centered) => "left",
        (Pos, Centered) => "right",
        (Centered, Centered) => "center",
    }
}

/// Half the room left over once the mock box is subtracted from the mock
/// screen on each axis — the mock-space distance at which a pinned edge's
/// position coincides with being centered. Stored margins are *fractions* of
/// this (see [`wf_config::OverlayConfig::margin_x`]), not raw pixels: a drag
/// that's N% of the way from flush-against-an-edge to centered in the mock
/// stores exactly N%, and `wf_overlay::layer::edge_margins` re-derives the
/// same N% against whatever real screen the overlay actually lands on — no
/// cross-monitor scale factor needed, and thus nothing that can be thrown
/// off by the settings window sitting on a different monitor than the game
/// (see issue where a drag near the mock's edge landed the real overlay
/// near center on a much wider monitor).
pub(crate) fn mock_max_margin(mock_screen: egui::Vec2, mock_box: egui::Vec2) -> egui::Vec2 {
    (mock_screen - mock_box) / 2.0
}

/// Top-left corner of a `size`-sized box anchored+margined on `screen`,
/// matching `wf_overlay::layer`'s own anchor semantics.
pub(crate) fn place_box(screen: egui::Rect, size: egui::Vec2, anchor: &str, margin_x: f32, margin_y: f32) -> egui::Pos2 {
    let (left, right, top, bottom) = edges_for(anchor);
    let x = if left {
        screen.left() + margin_x
    } else if right {
        screen.right() - margin_x - size.x
    } else {
        screen.left() + (screen.width() - size.x) / 2.0
    };
    let y = if top {
        screen.top() + margin_y
    } else if bottom {
        screen.bottom() - margin_y - size.y
    } else {
        screen.top() + (screen.height() - size.y) / 2.0
    };
    egui::pos2(x, y)
}

impl BrowseApp {
    /// The Home tab's Placement page (see [`HomeSubTab`]): the drag-to-place
    /// overlay mock, Opacity, and the Fissure panel toggle — every field here
    /// already live-applies to a running `wf-lite overlay` and saves itself on
    /// commit (drag-release/slider-release/checkbox toggle), so unlike
    /// [`Self::home_overview_tab`] there's no Save button on this page; the
    /// status line below shows the same feedback a button would.
    pub(crate) fn home_placement_tab(&mut self, ui: &mut egui::Ui) {
        let mut commit = false;

        ui.label("Overlay placement — drag the panel; it tracks the cursor except near the \
                   middle of each axis, where it eases into being centered.");
        ui.add_space(4.0);
        commit |= self.drag_to_place(ui);
        ui.add_space(10.0);

        egui::Grid::new("browse_settings_placement")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("Opacity");
                let r = ui.add(egui::Slider::new(&mut self.config.overlay.opacity, 0.1..=1.0));
                commit |= r.drag_stopped() || r.lost_focus();
                ui.end_row();

                ui.label("Fissure panel");
                if ui
                    .checkbox(&mut self.config.overlay.fissures, "show (off = reward picker only)")
                    .changed()
                {
                    commit = true;
                }
                ui.end_row();
            });

        if commit {
            self.commit_overlay_settings();
        }

        ui.add_space(10.0);
        ui.label(egui::RichText::new(&self.settings_status).weak());
    }

    /// Draw the mock screen + draggable overlay-panel box, updating
    /// `self.config.overlay.{anchor,margin_x,margin_y}` live every frame
    /// while dragging (local UI state only — no control-socket push here;
    /// see `commit_overlay_settings` for the on-release/commit push, matching
    /// the map's already-settled "commit, not per-frame" wire behavior).
    /// Returns whether a drag just ended, so callers can fold it into their
    /// own `commit` flag the same way the Opacity slider's `drag_stopped`
    /// already does.
    pub(crate) fn drag_to_place(&mut self, ui: &mut egui::Ui) -> bool {
        let mock_screen_size = egui::vec2(420.0, 260.0);
        let (screen, _) = ui.allocate_exact_size(mock_screen_size, egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(screen, 4, egui::Color32::from_gray(28));
        painter.rect_stroke(screen, 4, egui::Stroke::new(1.0, egui::Color32::from_gray(70)), egui::StrokeKind::Inside);

        // Stored margins are fractions of the max meaningful inset (see
        // `mock_max_margin`'s docs), not pixels — grow them back into the
        // mock's own pixel space to place the idle box, and shrink a
        // mock-space drag's derived pixel offset back down to a fraction
        // before storing it.
        let max = mock_max_margin(mock_screen_size, PLACE_BOX_SIZE);
        let idle_min = place_box(
            screen,
            PLACE_BOX_SIZE,
            &self.config.overlay.anchor,
            self.config.overlay.margin_x.clamp(0.0, 1.0) * max.x,
            self.config.overlay.margin_y.clamp(0.0, 1.0) * max.y,
        );
        let idle_rect = egui::Rect::from_min_size(idle_min, PLACE_BOX_SIZE);

        let rect = if let Some(pointer) = ui.ctx().pointer_latest_pos().filter(|_| self.dragging_placement) {
            let corner = pointer - self.drag_offset;
            let (rx, x_pin) = magnetic_axis(corner.x, screen.left(), screen.right(), PLACE_BOX_SIZE.x);
            let (ry, y_pin) = magnetic_axis(corner.y, screen.top(), screen.bottom(), PLACE_BOX_SIZE.y);
            let anchor = anchor_for(x_pin, y_pin);
            self.config.overlay.anchor = anchor.to_string();
            self.config.overlay.margin_x = (match x_pin {
                AxisPin::Neg => rx - screen.left(),
                AxisPin::Pos => screen.right() - (rx + PLACE_BOX_SIZE.x),
                AxisPin::Centered => 0.0,
            } / max.x)
                .clamp(0.0, 1.0);
            self.config.overlay.margin_y = (match y_pin {
                AxisPin::Neg => ry - screen.top(),
                AxisPin::Pos => screen.bottom() - (ry + PLACE_BOX_SIZE.y),
                AxisPin::Centered => 0.0,
            } / max.y)
                .clamp(0.0, 1.0);
            egui::Rect::from_min_size(egui::pos2(rx, ry), PLACE_BOX_SIZE)
        } else {
            idle_rect
        };

        let (fill, stroke) = if self.dragging_placement {
            (egui::Color32::from_rgba_unmultiplied(60, 130, 125, 190), egui::Color32::from_rgb(140, 230, 220))
        } else {
            (egui::Color32::from_rgb(45, 95, 92), egui::Color32::from_gray(200))
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 6, fill);
        painter.rect_stroke(rect, 6, egui::Stroke::new(1.5, stroke), egui::StrokeKind::Outside);
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Overlay", egui::FontId::proportional(12.0), egui::Color32::WHITE);

        let response = ui.interact(rect, ui.id().with("browse_settings_drag_box"), egui::Sense::click_and_drag());
        if response.drag_started() {
            self.dragging_placement = true;
            let pointer = response.interact_pointer_pos().unwrap_or(rect.center());
            self.drag_offset = pointer - rect.min;
        }
        let stopped = response.drag_stopped();
        if stopped {
            self.dragging_placement = false;
        }

        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!(
                "anchor = {}   margin_x = {:.0}%   margin_y = {:.0}%",
                self.config.overlay.anchor,
                self.config.overlay.margin_x.clamp(0.0, 1.0) * 100.0,
                self.config.overlay.margin_y.clamp(0.0, 1.0) * 100.0
            ))
            .weak()
            .monospace(),
        );

        if self.dragging_placement {
            ui.ctx().request_repaint();
        }
        stopped
    }

    /// Keep the running overlay's demo mode in sync with whether the
    /// Home / Placement sub-tab (where the drag-to-place preview lives —
    /// this app folded its old standalone Settings destination into Home,
    /// #77) is *actually* focused: that sub-tab being selected *and* the
    /// `wf-browse` window having real OS-level input focus, not just being
    /// the last-selected tab. Tab selection alone isn't enough — leaving
    /// `wf-browse` sitting in the background on Placement while playing
    /// (the common case: adjust placement, then alt-tab into the game)
    /// would otherwise never register as "left", leaving demo mode stuck
    /// on and burying the real fissure/reward panels under curated content
    /// indefinitely. Gated on Placement specifically (not all of Home) so
    /// Overview and Fissures — which don't preview the overlay — don't
    /// needlessly swap live gameplay content out for demo content. Entering
    /// shows real curated content for a true WYSIWYG preview, leaving
    /// resumes live data. Best-effort and idempotent: called every frame,
    /// it only actually sends a command when the desired state changes
    /// from what we've last confirmed. If a `demo-on` fails because no
    /// overlay is running yet, auto-launches one detached instance (once
    /// per "trying to reach demo mode" stretch, not once per failed frame)
    /// and keeps retrying — covers both "no overlay at all" and "overlay
    /// still starting, control socket not bound yet".
    ///
    /// The overlay holds demo mode only as a lease (#125): while it's wanted,
    /// `demo-on` is re-sent every [`wf_config::control::DEMO_RENEW`] and a
    /// repaint is scheduled so this keeps running. If this app stops
    /// rendering (hidden window, crash, kill), the renewals stop and the
    /// overlay falls back to live content by itself.
    pub(crate) fn sync_demo_mode(&mut self, ctx: &egui::Context) {
        // `None` (focus unknown on this backend) defaults to "not focused"
        // rather than "focused" — if we can't tell, err toward not
        // clobbering live gameplay with demo content over a false positive.
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(false);
        let want_active =
            self.tab == Tab::Home && self.home_sub_tab == HomeSubTab::Placement && focused;
        if want_active {
            ctx.request_repaint_after(wf_config::control::DEMO_RENEW);
        }
        let renew_due = self
            .demo_renewed
            .is_none_or(|t| t.elapsed() >= wf_config::control::DEMO_RENEW);
        if want_active == self.demo_active && !(want_active && renew_due) {
            return;
        }
        if want_active {
            match wf_config::control::send_command(wf_config::control::DEMO_ON_CMD) {
                Ok(()) => {
                    self.demo_active = true;
                    self.demo_renewed = Some(std::time::Instant::now());
                    self.overlay_launch_tried = false;
                }
                // A renewal failing means the overlay went away: fall back
                // to the "not reached yet" path so it gets relaunched.
                Err(_) if self.demo_active => {
                    self.demo_active = false;
                    self.demo_renewed = None;
                }
                Err(_) if !self.overlay_launch_tried => {
                    self.overlay_launch_tried = true;
                    self.launch_overlay_detached();
                }
                Err(_) => {}
            }
        } else {
            let _ = wf_config::control::send_command(wf_config::control::DEMO_OFF_CMD);
            self.demo_active = false;
            self.demo_renewed = None;
            self.overlay_launch_tried = false;
        }
    }

    /// Fire-and-forget `<self> overlay`, left running after this process
    /// exits — the same re-exec mechanism `wf-tray`'s `spawn_self`/
    /// `run_detached` use to auto-start the overlay, duplicated here since
    /// those are private to that crate and this is a two-line spawn.
    pub(crate) fn launch_overlay_detached(&self) {
        let bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("wf-lite"));
        match std::process::Command::new(&bin).arg("overlay").spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => tracing::error!("could not launch overlay: {e}"),
        }
    }

    /// Persist `self.config` to `self.config_path`, then push its
    /// anchor/margin/opacity/fissures fields to a running `wf-lite overlay`
    /// over the control socket (see `wf_config::control`) — live-apply and
    /// save are the same action here (wayfinder map #82), so every commit
    /// that touches those fields does both. The push is best-effort: no
    /// overlay running just leaves a status line saying so, it doesn't fail
    /// the save.
    pub(crate) fn commit_overlay_settings(&mut self) {
        match self.config.save(&self.config_path) {
            Ok(()) => {
                let live = wf_config::control::LiveOverlaySettings::from(&self.config.overlay);
                let cmd = wf_config::control::format_apply_settings(&live);
                match wf_config::control::send_command(&cmd) {
                    Ok(()) => self.settings_status = "Saved & applied".to_string(),
                    Err(e) => self.settings_status = format!("Saved (not applied: {e:#})"),
                }
            }
            Err(e) => self.settings_status = format!("Save failed: {e:#}"),
        }
    }
}

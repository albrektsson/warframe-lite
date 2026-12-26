//! Displays the overlay panel as a Wayland `wlr-layer-shell` surface.
//!
//! KWin (KDE Plasma) implements `wlr-layer-shell`, so this creates a top-layer,
//! click-through, always-on-top surface anchored to a screen corner. New frames
//! are pushed in via an [`mpsc`](std::sync::mpsc) channel of [`Canvas`]es; a
//! calloop timer drains the channel and repaints, so counting-down ETAs stay
//! fresh without the caller driving Wayland directly.

use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use smithay_client_toolkit::reexports::calloop::{
    channel,
    timer::{TimeoutAction, Timer},
    EventLoop,
};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_shm, wl_surface},
    Connection, QueueHandle,
};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};

use crate::canvas::Canvas;

/// A window rectangle on the X root: `(x, y, width, height)`.
pub type WindowRect = (i32, i32, u32, u32);

/// A live placement update pushed over `placement_rx`: the new [`Placement`]
/// paired with a freshly re-queried [`WindowRect`] (see [`run`]'s docs and
/// [`State::apply_placement`]). `pub` so the caller wiring up `run`'s
/// `placement_tx`/`placement_rx` channel (`wf-lite`'s control-socket
/// listener) can name the same type rather than repeating the tuple.
pub type PlacementUpdate = (Placement, Option<WindowRect>);

/// Where to anchor the overlay on screen. `margin_x`/`margin_y` are
/// fractions of the maximum meaningful inset on that axis (`0.0` flush
/// against the anchored edge, `1.0` centered) rather than raw pixels — see
/// [`edge_margins`] for the real-pixel conversion. Resolution-independent by
/// construction, so the same `Placement` lands in the same relative spot
/// whichever monitor it's ultimately applied to.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub anchor: Anchor,
    pub margin_x: f32,
    pub margin_y: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            anchor: Anchor::TOP.union(Anchor::RIGHT),
            margin_x: 0.05,
            margin_y: 0.05,
        }
    }
}

impl Placement {
    /// Build a placement from a config anchor string (`top-left`, `top-right`,
    /// `bottom-left`, `bottom-right`, `top`, `bottom`, `left`, `right`,
    /// `center`). Unrecognised values fall back to top-right.
    pub fn parse(anchor: &str, margin_x: f32, margin_y: f32) -> Self {
        let a = match anchor.trim().to_lowercase().as_str() {
            "top-left" | "top_left" | "topleft" => Anchor::TOP.union(Anchor::LEFT),
            "top-right" | "top_right" | "topright" => Anchor::TOP.union(Anchor::RIGHT),
            "bottom-left" | "bottom_left" | "bottomleft" => Anchor::BOTTOM.union(Anchor::LEFT),
            "bottom-right" | "bottom_right" | "bottomright" => Anchor::BOTTOM.union(Anchor::RIGHT),
            "top" => Anchor::TOP,
            "bottom" => Anchor::BOTTOM,
            "left" => Anchor::LEFT,
            "right" => Anchor::RIGHT,
            "center" | "centre" => Anchor::empty(),
            other => {
                tracing::warn!("unknown overlay anchor {other:?}, using top-right");
                Anchor::TOP.union(Anchor::RIGHT)
            }
        };
        Self { anchor: a, margin_x, margin_y }
    }
}

/// How often [`run`] checks for a new frame to draw.
const REDRAW_CHECK: Duration = Duration::from_millis(50);

/// Run the overlay until the compositor closes it or the process exits.
///
/// `initial` is drawn immediately; every [`Canvas`] received on `rx` thereafter
/// replaces it on the next timer tick. `window` is the game window's rectangle on
/// the X root (`x, y, w, h`): its centre picks the monitor the overlay appears on,
/// and its edges are folded into the anchor margins so the panel hugs the game
/// window's corner even when the game is borderless-windowed rather than
/// fullscreen. `None` lets the compositor choose the output and uses plain insets.
///
/// Every [`PlacementUpdate`] received on `placement_rx` thereafter re-anchors
/// the layer surface against the update's placement and window rectangle — in
/// place when the window is still on the same monitor, by recreating the
/// surface on the window's monitor otherwise — so both a settings UI and a
/// window tracker can drive placement live (see [`State::apply_placement`]).
pub fn run(
    initial: Canvas,
    rx: Receiver<Canvas>,
    placement: Placement,
    placement_rx: Receiver<PlacementUpdate>,
    window: Option<WindowRect>,
) -> Result<()> {
    let (mut state, mut event_loop) = State::connect(initial, placement, window)?;
    state.create_layer();

    // Redraw timer: drain pending frames/placement updates and repaint/reposition.
    event_loop
        .handle()
        .insert_source(Timer::from_duration(REDRAW_CHECK), move |_, _, state| {
            if let Some(canvas) = rx.try_iter().last() {
                state.canvas = canvas;
                if state.configured {
                    state.draw();
                }
            }
            if let Some((placement, window)) = placement_rx.try_iter().last() {
                state.apply_placement(placement, window);
            }
            TimeoutAction::ToDuration(REDRAW_CHECK)
        })
        .map_err(|e| anyhow::anyhow!("inserting timer: {e}"))?;

    tracing::info!("overlay running ({}x{})", state.width, state.height);
    while !state.closed {
        event_loop
            .dispatch(Duration::from_millis(500), &mut state)
            .context("event loop dispatch")?;
        state.closed = state.layer_closed;
    }
    tracing::info!("overlay closed by compositor");
    Ok(())
}

/// A picture to lay over part of the game, with its top-left corner at `(x, y)`
/// on the X root.
pub struct Cover {
    pub canvas: Canvas,
    pub x: i32,
    pub y: i32,
}

/// A second click-through surface, for [`Cover`]s. It exists only while there is
/// one to show, so it can't cost the game anything the rest of the time.
#[derive(Clone)]
pub struct CoverSurface(Arc<channel::Sender<Option<Cover>>>);

impl CoverSurface {
    /// Start the surface on its own thread. If that fails it's logged, and
    /// covers are ignored.
    pub fn start() -> Self {
        let (tx, rx) = channel::channel();
        std::thread::spawn(move || {
            if let Err(e) = run_covers(rx) {
                tracing::warn!("can't draw over the game: {e:#}");
            }
        });
        Self(Arc::new(tx))
    }

    /// Show `cover`, or nothing, from right now on.
    pub fn set(&self, cover: Option<Cover>) {
        let _ = self.0.send(cover);
    }
}

fn run_covers(rx: channel::Channel<Option<Cover>>) -> Result<()> {
    let placement = Placement { anchor: Anchor::TOP.union(Anchor::LEFT), margin_x: 0.0, margin_y: 0.0 };
    let (mut state, mut event_loop) = State::connect(Canvas::new(1, 1), placement, None)?;
    // Placed by the pixel: desktop panels mustn't push it aside.
    state.exclusive_zone = -1;
    event_loop
        .handle()
        .insert_source(rx, |event, _, state| match event {
            channel::Event::Msg(cover) => state.cover(cover),
            channel::Event::Closed => state.closed = true,
        })
        .map_err(|e| anyhow::anyhow!("inserting channel: {e}"))?;
    while !state.closed {
        event_loop.dispatch(None, &mut state).context("event loop dispatch")?;
        // The compositor taking the surface away (e.g. its monitor is gone)
        // only ends this cover.
        if std::mem::take(&mut state.layer_closed) {
            state.layer = None;
        }
    }
    Ok(())
}

struct State {
    registry_state: RegistryState,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    layer: Option<LayerSurface>,
    width: u32,
    height: u32,
    canvas: Canvas,
    /// The game window's rectangle. Set once at startup, then overwritten by
    /// [`Self::apply_placement`] with whatever the caller re-queried just
    /// before pushing a live [`Placement`] — the startup snapshot alone
    /// isn't safe to keep reusing: the overlay is deliberately started early
    /// (see [`run`]'s docs), often while the game is still on a
    /// loading/menu-sized window, so a margin recomputed against that stale
    /// rectangle can land far from where the same anchor/margin values
    /// would land against the game's actual, current window (see the
    /// regression this fixed: settings showing `top-right` while the
    /// rendered overlay sat near screen-center, traced to exactly this
    /// staleness).
    window: Option<WindowRect>,
    /// The placement currently applied, kept so a surface recreated on another
    /// monitor (see [`Self::apply_placement`]) keeps the same anchor/margins.
    placement: Placement,
    qh: QueueHandle<State>,
    compositor: CompositorState,
    layer_shell: LayerShell,
    /// How the surface treats space reserved by desktop panels: 0 avoids it, -1
    /// ignores it.
    exclusive_zone: i32,
    /// The output the layer surface was created on (`None`: compositor's
    /// choice, because the game window wasn't found or sat on no known output).
    chosen_output: Option<wl_output::WlOutput>,
    /// `chosen_output`'s logical geometry, re-read whenever the surface is
    /// (re)created.
    chosen_geom: Option<((i32, i32), (i32, i32))>,
    configured: bool,
    /// The compositor closed the surface.
    layer_closed: bool,
    /// The event loop should end.
    closed: bool,
}

impl State {
    /// Connect to the compositor and learn the output layout. No surface yet.
    fn connect(
        canvas: Canvas,
        placement: Placement,
        window: Option<WindowRect>,
    ) -> Result<(State, EventLoop<'static, State>)> {
        let conn = Connection::connect_to_env().context("connecting to Wayland ($WAYLAND_DISPLAY)")?;
        let (globals, mut event_queue) = registry_queue_init(&conn).context("registry init")?;
        let qh: QueueHandle<State> = event_queue.handle();
        let shm = Shm::bind(&globals, &qh).context("wl_shm missing")?;
        let (width, height) = (canvas.width, canvas.height);

        let mut state = State {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            pool: SlotPool::new((width * height * 4) as usize, &shm).context("creating shm pool")?,
            shm,
            layer: None,
            width,
            height,
            canvas,
            window,
            placement,
            compositor: CompositorState::bind(&globals, &qh).context("wl_compositor missing")?,
            layer_shell: LayerShell::bind(&globals, &qh)
                .context("wlr-layer-shell not supported by compositor")?,
            exclusive_zone: 0, // don't reserve desktop space
            qh,
            chosen_output: None,
            chosen_geom: None,
            configured: false,
            layer_closed: false,
            closed: false,
        };
        // A couple of roundtrips, for the xdg-output info.
        for _ in 0..2 {
            event_queue.roundtrip(&mut state).context("output roundtrip")?;
        }

        let event_loop = EventLoop::try_new().context("creating calloop event loop")?;
        WaylandSource::new(conn, event_queue)
            .insert(event_loop.handle())
            .map_err(|e| anyhow::anyhow!("inserting Wayland source: {e}"))?;
        Ok((state, event_loop))
    }

    /// Show `cover` in place of the current one, or nothing.
    fn cover(&mut self, cover: Option<Cover>) {
        let Some(Cover { canvas, x, y }) = cover else {
            self.layer = None; // destroys it
            return;
        };
        let window = Some((x, y, canvas.width, canvas.height));
        (self.width, self.height) = (canvas.width, canvas.height);
        self.canvas = canvas;
        if self.layer.is_some() && self.window == window {
            if self.configured {
                self.draw();
            }
            return;
        }
        self.window = window;
        self.layer = None;
        self.create_layer();
    }

    /// Blit the current canvas into a fresh shm buffer and commit it.
    fn draw(&mut self) {
        if self.layer.is_none() {
            return;
        }
        let stride = self.width as i32 * 4;
        let (buffer, canvas_slice) = match self.pool.create_buffer(
            self.width as i32,
            self.height as i32,
            stride,
            wl_shm::Format::Argb8888,
        ) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("shm create_buffer failed: {e}");
                return;
            }
        };

        let src = self.canvas.to_argb_premul();
        let n = src.len().min(canvas_slice.len());
        canvas_slice[..n].copy_from_slice(&src[..n]);

        let surface = self.layer.as_ref().unwrap().wl_surface();
        if let Err(e) = buffer.attach_to(surface) {
            tracing::error!("attach buffer failed: {e}");
            return;
        }
        surface.damage_buffer(0, 0, self.width as i32, self.height as i32);
        surface.commit();
    }

    /// The output containing the centre of `self.window`, if any.
    fn output_for_window(&self) -> Option<wl_output::WlOutput> {
        let (x, y, w, h) = self.window?;
        pick_output(&self.output_state, x + w as i32 / 2, y + h as i32 / 2)
    }

    /// Create the layer surface on the monitor holding `self.window` (or the
    /// compositor's choice when that's unknown) at `self.placement`.
    fn create_layer(&mut self) {
        let chosen = self.output_for_window();
        self.chosen_geom = chosen
            .as_ref()
            .and_then(|o| self.output_state.info(o))
            .and_then(|i| Some((i.logical_position?, i.logical_size?)));
        if chosen.is_some() {
            tracing::debug!("overlay placed on the monitor containing the game window {:?}", self.window);
        }
        let (top, right, bottom, left) =
            edge_margins(self.placement, self.window, self.chosen_geom, (self.width, self.height));

        let surface = self.compositor.create_surface(&self.qh);
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            surface,
            Layer::Overlay,
            Some("warframe-lite"),
            chosen.as_ref(),
        );
        layer.set_anchor(self.placement.anchor);
        layer.set_size(self.width, self.height);
        layer.set_margin(top, right, bottom, left);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_exclusive_zone(self.exclusive_zone);

        // Empty input region → fully click-through (input passes to the game).
        if let Ok(region) = Region::new(&self.compositor) {
            layer.wl_surface().set_input_region(Some(region.wl_region()));
            region.wl_region().destroy();
        }
        layer.commit(); // triggers the initial configure
        self.chosen_output = chosen;
        self.configured = false;
        self.layer = Some(layer);
    }

    /// Re-anchor the layer surface to a new [`Placement`] and/or a freshly
    /// re-queried game `window` — pushed both by a settings UI over the
    /// control socket and by the caller's window tracker whenever the game
    /// window moves or resizes. The startup snapshot alone isn't safe to keep
    /// (see [`State::window`]'s docs).
    ///
    /// A `None` window (game closed or briefly not found) keeps the last known
    /// rectangle rather than snapping the panel to the output's corner. When
    /// the window now sits on a different monitor than the surface — or the
    /// surface was created on the compositor's default output because the game
    /// wasn't up yet — the surface is recreated on the right monitor, since a
    /// layer surface's output is fixed at creation. Otherwise it's re-anchored
    /// in place with `set_anchor`/`set_margin`/`set_size` and a `commit()`.
    fn apply_placement(&mut self, placement: Placement, window: Option<WindowRect>) {
        if self.layer.is_none() {
            return;
        }
        self.placement = placement;
        if window.is_some() {
            self.window = window;
        }
        let target = self.output_for_window();
        if target.is_some() && target != self.chosen_output {
            // Dropping the old LayerSurface destroys it.
            self.layer = None;
            self.create_layer();
            tracing::info!("overlay moved to the game window's monitor");
            return;
        }
        let layer = self.layer.as_ref().unwrap();
        let (top, right, bottom, left) =
            edge_margins(placement, self.window, self.chosen_geom, (self.width, self.height));
        layer.set_anchor(placement.anchor);
        layer.set_size(self.width, self.height);
        layer.set_margin(top, right, bottom, left);
        layer.commit();
        tracing::info!("overlay placement updated live");
    }
}

/// Convert a placement's x/y margin *fractions* (see [`Placement`]'s docs)
/// into real pixel insets against a `(width, height)` container — the game
/// window when known, else the output, else a synthetic fallback (see
/// [`edge_margins`]). `0.0` gives `0` px (flush against the edge); `1.0`
/// gives half of whatever room is left after the panel itself, which is
/// exactly the offset at which the panel's anchored edge coincides with the
/// container's centre.
fn margin_px(fraction_x: f32, fraction_y: f32, container: (i32, i32), panel: (u32, u32)) -> (i32, i32) {
    let max_x = (container.0 - panel.0 as i32).max(0) as f32 / 2.0;
    let max_y = (container.1 - panel.1 as i32).max(0) as f32 / 2.0;
    (
        (fraction_x.clamp(0.0, 1.0) * max_x).round() as i32,
        (fraction_y.clamp(0.0, 1.0) * max_y).round() as i32,
    )
}

/// Margins (`top, right, bottom, left`) that place the panel at the placement's
/// x/y insets from the game window's corner. Given the window rect and its
/// output's logical geometry, each edge margin is the gap from that output edge to
/// the matching window edge plus the inset (in real pixels — see [`margin_px`],
/// resolved against the window's own size so the inset fraction is relative to
/// the window the panel is being placed inside of); the compositor only applies
/// the margins on the anchored edges, so whichever corner [`Placement`] anchors
/// to, the panel lands the requested inset inside the game window there. Falls
/// back to the output's own size when the window rect is unknown (compositor-
/// chosen output / fullscreen, where window edges equal output edges), or to a
/// synthetic container sized off the panel itself when neither is known.
fn edge_margins(
    placement: Placement,
    window: Option<WindowRect>,
    output: Option<((i32, i32), (i32, i32))>,
    panel: (u32, u32),
) -> (i32, i32, i32, i32) {
    if let (Some((wx, wy, ww, wh)), Some(((lx, ly), (lw, lh)))) = (window, output) {
        let (mx, my) = margin_px(placement.margin_x, placement.margin_y, (ww as i32, wh as i32), panel);
        let top = (wy - ly) + my;
        let left = (wx - lx) + mx;
        let right = (lx + lw) - (wx + ww as i32) + mx;
        let bottom = (ly + lh) - (wy + wh as i32) + my;
        return (top.max(0), right.max(0), bottom.max(0), left.max(0));
    }
    let container = output
        .map(|(_, (lw, lh))| (lw, lh))
        .unwrap_or((panel.0 as i32 * 2, panel.1 as i32 * 2));
    let (mx, my) = margin_px(placement.margin_x, placement.margin_y, container, panel);
    (my, mx, my, mx)
}

/// Pick the [`wl_output`](wl_output::WlOutput) whose logical geometry contains
/// the point `(px, py)` — used to place the overlay on the game's monitor.
fn pick_output(
    output_state: &OutputState,
    px: i32,
    py: i32,
) -> Option<wl_output::WlOutput> {
    for output in output_state.outputs() {
        let Some(info) = output_state.info(&output) else {
            continue;
        };
        if let (Some((lx, ly)), Some((lw, lh))) = (info.logical_position, info.logical_size) {
            if px >= lx && px < lx + lw && py >= ly && py < ly + lh {
                tracing::debug!("target ({px},{py}) → output at ({lx},{ly}) {lw}x{lh}");
                return Some(output);
            }
        }
    }
    None
}

impl LayerShellHandler for State {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        // Not for one we've already replaced.
        self.layer_closed = self.layer.as_ref() == Some(layer);
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if self.layer.as_ref() != Some(layer) {
            return; // meant for one we've already replaced
        }
        // Honor a non-zero size hint from the compositor; otherwise keep ours.
        let (w, h) = configure.new_size;
        if w != 0 && h != 0 {
            self.width = w;
            self.height = h;
        }
        self.configured = true;
        self.draw();
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState];
}

delegate_registry!(State);

smithay_client_toolkit::delegate_dispatch2!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_maps_corner_strings() {
        assert_eq!(
            Placement::parse("bottom-left", 0.1, 0.2).anchor,
            Anchor::BOTTOM.union(Anchor::LEFT)
        );
        // unknown falls back to top-right, preserving margins.
        let p = Placement::parse("nonsense", 0.5, 0.7);
        assert_eq!(p.anchor, Anchor::TOP.union(Anchor::RIGHT));
        assert_eq!((p.margin_x, p.margin_y), (0.5, 0.7));
    }

    #[test]
    fn fullscreen_window_gives_bare_insets() {
        // Window exactly fills its output → margins are just the fraction-derived
        // insets, resolved against the 3440x1440 output and a 460x340 panel:
        // max_x = (3440-460)/2 = 1490, max_y = (1440-340)/2 = 550.
        let p = Placement::parse("top-right", 0.2, 0.1);
        let m = edge_margins(p, Some((0, 0, 3440, 1440)), Some(((0, 0), (3440, 1440))), (460, 340));
        assert_eq!(m, (55, 298, 55, 298)); // top, right, bottom, left
    }

    #[test]
    fn windowed_offset_folds_into_margins() {
        // A 100x60 panel placed inside a 1000x800 window at (100,50), itself
        // inside a 1920x1080 output: max_x = (1000-100)/2 = 450,
        // max_y = (800-60)/2 = 370.
        let p = Placement::parse("top-right", 0.2, 0.1);
        let (top, right, bottom, left) =
            edge_margins(p, Some((100, 50, 1000, 800)), Some(((0, 0), (1920, 1080))), (100, 60));
        assert_eq!(top, 50 + 37);
        assert_eq!(left, 100 + 90);
        assert_eq!(right, (1920 - 1100) + 90);
        assert_eq!(bottom, (1080 - 850) + 37);
    }

    #[test]
    fn unknown_geometry_falls_back_to_a_panel_sized_container() {
        // No window, no output → container defaults to double the panel's own
        // size: max_x = (200-100)/2 = 50, max_y = (120-60)/2 = 30.
        let p = Placement::parse("top-left", 0.4, 0.5);
        assert_eq!(edge_margins(p, None, None, (100, 60)), (15, 20, 15, 20));
    }

    #[test]
    fn margin_fractions_are_clamped_to_0_1() {
        // Stale/garbage fractions (e.g. a leftover absolute-pixel value from
        // before margins became fractions) must clamp rather than blow past
        // the container or go negative.
        let p = Placement::parse("top-right", 5.0, -1.0);
        let m = edge_margins(p, Some((0, 0, 2000, 1000)), Some(((0, 0), (2000, 1000))), (400, 200));
        assert_eq!(m, (0, 800, 0, 800));
    }
}

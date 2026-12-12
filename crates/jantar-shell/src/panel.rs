//! The panel: a layer surface on one edge of an output.

use std::time::{Duration, Instant};

use jantar_config::{Align, Config, Edge, Length, Panel as PanelConfig};
use jantar_ui::{Button, Ctx, PointerEvent, Rect as UiRect, Size, Text, Widget, layout};
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_output::WlOutput, wl_shm::Format},
        },
        protocols::wp::{
            alpha_modifier::v1::client::wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1,
            fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
        },
    },
    seat::pointer::PointerEventKind,
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{FillRule, FilterQuality, Paint, Pattern, Pixmap, Rect, SpreadMode, Transform};

use crate::loader::SharedBackdrop;

use crate::panel_edit::{Edit, EditEvent};
use crate::render::{self};
use crate::scale::SurfaceScale;
use crate::shell::{Globals, Shell};
use smithay_client_toolkit::compositor::Region;

/// Where and how big the panel surface is, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub anchor: Anchor,
    /// Requested surface size; 0 means "stretch between the anchored edges".
    pub width: u32,
    pub height: u32,
    pub exclusive_zone: i32,
    /// Margins (top, right, bottom, left) that place a shorter panel at the start or end.
    pub margin: (i32, i32, i32, i32),
    /// Transparent room on the inner side for magnified icons and the launcher's logo
    /// (logical px); the surface is that much thicker than the panel, the exclusive zone
    /// is not.
    pub room: u32,
}

/// How far the launcher's logo sticks out of the panel (logical px), 0 without it.
fn launcher_room(cfg: &PanelConfig) -> u32 {
    if !cfg.widgets.iter().any(|w| w == "launcher") {
        return 0;
    }
    crate::widgets::launcher_overhang(cfg.widget.launcher.size.get(), cfg.size.get())
}

/// Room for magnified icons on a panel. Pinned icons are 0.6 of its thickness and grow
/// from the outer end of their normal place (0.8 of the thickness from the screen edge).
fn magnify_room(cfg: &PanelConfig) -> u32 {
    let m = &cfg.magnify;
    if !m.enabled || !cfg.widgets.iter().any(|w| w == "pinned") {
        return 0;
    }
    let t = cfg.size.get() as f32;
    (t * 0.6 * m.scale.get() - t * 0.8).ceil().max(0.0) as u32
}

/// Compute the panel geometry for an output of logical size `output` (w, h).
pub fn geometry(cfg: &PanelConfig, output: (u32, u32)) -> Geometry {
    let thickness = cfg.size.get();
    let horizontal = cfg.edge.is_horizontal();
    let edge_len = if horizontal { output.0 } else { output.1 };
    // Length along the edge; `None` = full edge (stretch with both side anchors).
    let along = match cfg.length {
        Length::Percent(p) if p >= 100.0 => None,
        Length::Percent(p) => Some(((edge_len as f32) * p / 100.0).round().max(1.0) as u32),
        Length::Px(px) if px >= edge_len && edge_len > 0 => None,
        Length::Px(px) => Some(px),
    };
    let edge_anchor = match cfg.edge {
        Edge::Bottom => Anchor::BOTTOM,
        Edge::Top => Anchor::TOP,
        Edge::Left => Anchor::LEFT,
        Edge::Right => Anchor::RIGHT,
    };
    let (start, end) = if horizontal {
        (Anchor::LEFT, Anchor::RIGHT)
    } else {
        (Anchor::TOP, Anchor::BOTTOM)
    };
    // The exclusive zone only works when the surface is anchored to its edge alone or to
    // the edge and both perpendicular edges (not to a corner). So a shorter panel at the
    // start/end is anchored to all three, stretched (length 0) and shortened by a margin:
    // with a fixed length and both side anchors wlroots centers it and ignores margins.
    let rest = along.map_or(0, |l| edge_len.saturating_sub(l)) as i32;
    let (side, len, before, after) = match (along, cfg.align) {
        (None, _) => (start | end, 0, 0, 0),
        (Some(_), Align::Start) => (start | end, 0, 0, rest),
        (Some(_), Align::End) => (start | end, 0, rest, 0),
        // Anchoring only the edge centers the surface along it.
        (Some(l), Align::Center) => (Anchor::empty(), l, 0, 0),
    };
    let margin = if horizontal {
        (0, after, 0, before)
    } else {
        (before, 0, after, 0)
    };
    let room = magnify_room(cfg).max(launcher_room(cfg));
    let (width, height) = if horizontal {
        (len, thickness + room)
    } else {
        (thickness + room, len)
    };
    Geometry {
        anchor: edge_anchor | side,
        width,
        height,
        // A panel that hides leaves the room to the windows.
        exclusive_zone: if cfg.autohide { 0 } else { thickness as i32 },
        margin,
        room,
    }
}

pub struct Panel {
    pub layer: LayerSurface,
    geom: Geometry,
    /// A new geometry was sent: its configure redraws even with the same size (a panel
    /// moved to the opposite edge keeps it, but its bar and room swap sides).
    geom_sent: bool,
    size: (u32, u32),
    scale: SurfaceScale,
    configured: bool,
    pool: Option<SlotPool>,
    format: Format,
    widgets: Vec<Box<dyn Widget>>,
    /// Where each widget was drawn last time (buffer pixels), to damage only what changed.
    rects: Vec<UiRect>,
    /// The same, kept for pointer events (`rects` is cleared until a frame is shown).
    hit: Vec<UiRect>,
    /// The widget under the pointer, and the one a button was pressed on (it gets the
    /// events until the release).
    hovered: Option<usize>,
    pressed: Option<usize>,
    /// Parts of a wheel step carried to the next event.
    scroll_rest: (i32, f64),
    /// The panel takes the keyboard while its application menu is open: labwc gives a
    /// layer surface's popup the keyboard only when the layer surface accepts it.
    keyboard: bool,
    /// Edit mode (outlines, dragging, end buttons) when on.
    edit: Option<Edit>,
    /// The input region last set (logical rects), None = the whole surface.
    input: Option<Vec<UiRect>>,
    /// Where the launcher's logo reaches out of the bar (logical px of the surface).
    reach: Option<UiRect>,
    /// Fading the whole surface (autohide), when the compositor can.
    alpha: Option<WpAlphaModifierSurfaceV1>,
    /// How much of the panel shows (1 = all, 0 = hidden), and the fade in progress.
    shown: f32,
    fade: Option<Fade>,
    /// When the panel starts to fade out (autohide, the pointer left it).
    hide_at: Option<Instant>,
    /// The pointer is over the panel.
    inside: bool,
    /// The wallpaper's small copy and the output's logical size, for `[panel] blur`; the
    /// blurred copy is made on first use (radius in its px).
    backdrop: Option<(SharedBackdrop, (u32, u32))>,
    blurred: Option<(usize, Pixmap)>,
}

/// A fade of the panel from `from` to `to` (how much of it shows).
#[derive(Debug, Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    last: Instant,
}

/// Autohide: the time after the pointer leaves, the fade, its frame interval.
const HIDE_DELAY: Duration = Duration::from_millis(800);
const FIRST_HIDE: Duration = Duration::from_millis(1500);
const FADE_TIME: Duration = Duration::from_millis(200);
const FADE_STEP: Duration = Duration::from_millis(16);
/// How much of the panel's opacity its color keeps over a blurred wallpaper.
const BLUR_TINT: f32 = 0.7;
/// The strip at the screen edge that brings a hidden panel back (logical px).
const REVEAL: u32 = 2;

/// What a pointer event on the panel asks of the shell.
pub enum PanelOut {
    Widget(PanelRequest),
    Edit(EditEvent),
}

/// The side of a panel on `edge` that faces the middle of the screen.
fn inner_side(edge: Edge) -> jantar_ui::Side {
    match edge {
        Edge::Bottom => jantar_ui::Side::Top,
        Edge::Top => jantar_ui::Side::Bottom,
        Edge::Left => jantar_ui::Side::Right,
        Edge::Right => jantar_ui::Side::Left,
    }
}

/// A widget's request, with its place on the panel (logical px) to put a menu next to.
pub struct PanelRequest {
    pub request: jantar_ui::Request,
    pub widget: (f64, f64, f64, f64),
}

/// What drawing needs from the shell.
pub struct Env<'a> {
    pub globals: &'a Globals,
    pub text: &'a mut Text,
    pub config: &'a Config,
}

/// Padding at both ends of the panel and spacing between widgets (logical px).
const PADDING: u32 = 4;
const SPACING: u32 = 6;

impl Panel {
    pub fn new(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        output: &WlOutput,
        geom: Geometry,
        scale: i32,
        widgets: Vec<Box<dyn Widget>>,
    ) -> Self {
        let surface = globals.compositor.create_surface(qh);
        let layer = globals.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Top,
            Some("jantar-panel"),
            Some(output),
        );
        let scale = SurfaceScale::new(globals, qh, layer.wl_surface(), scale.max(1) as u32 * 120);
        let alpha = globals
            .alpha_modifier
            .as_ref()
            .map(|a| a.get_surface(layer.wl_surface(), qh, crate::shell::Ignore));
        let panel = Self {
            layer,
            geom,
            geom_sent: false,
            size: (0, 0),
            scale,
            configured: false,
            pool: None,
            format: render::pick_format(&globals.shm),
            widgets,
            rects: Vec::new(),
            hit: Vec::new(),
            hovered: None,
            pressed: None,
            scroll_rest: (0, 0.0),
            keyboard: false,
            edit: None,
            input: None,
            reach: None,
            alpha,
            shown: 1.0,
            fade: None,
            hide_at: None,
            inside: false,
            backdrop: None,
            blurred: None,
        };
        panel.apply_geometry(geom);
        panel
    }

    /// Send a new geometry when it differs from the current one; takes effect on the next
    /// configure.
    /// True when it changed (a configure with the new size follows).
    pub fn set_geometry(&mut self, geom: Geometry) -> bool {
        if geom == self.geom {
            return false;
        }
        self.geom = geom;
        self.geom_sent = true;
        self.apply_geometry(geom);
        true
    }

    fn apply_geometry(&self, geom: Geometry) {
        self.layer.set_anchor(geom.anchor);
        self.layer.set_size(geom.width, geom.height);
        self.layer.set_exclusive_zone(geom.exclusive_zone);
        let (top, right, bottom, left) = geom.margin;
        self.layer.set_margin(top, right, bottom, left);
        self.layer.set_keyboard_interactivity(self.interactivity());
        self.layer.commit();
    }

    fn interactivity(&self) -> KeyboardInteractivity {
        if self.keyboard {
            KeyboardInteractivity::Exclusive
        } else if self.edit.is_some() {
            // Esc ends the edit mode; other programs still get the keyboard on a click.
            KeyboardInteractivity::OnDemand
        } else {
            KeyboardInteractivity::None
        }
    }

    /// The panel's top left corner on an output of logical size `out`.
    pub fn origin(&self, out: (u32, u32)) -> (f64, f64) {
        let (top, right, bottom, left) = self.geom.margin;
        let a = self.geom.anchor;
        let place = |len: u32, size: u32, start: Anchor, end: Anchor, m0: i32, m1: i32| -> f64 {
            if a.contains(start) {
                f64::from(m0)
            } else if a.contains(end) {
                f64::from(len) - f64::from(size) - f64::from(m1)
            } else {
                (f64::from(len) - f64::from(size)) / 2.0
            }
        };
        (
            place(out.0, self.size.0, Anchor::LEFT, Anchor::RIGHT, left, right),
            place(out.1, self.size.1, Anchor::TOP, Anchor::BOTTOM, top, bottom),
        )
    }

    pub fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    /// A new panel starts in edit mode (drawn on its first configure).
    pub fn begin_editing(&mut self, edge: Edge) {
        self.edit = Some(Edit::new(edge));
        self.layer.set_keyboard_interactivity(self.interactivity());
    }

    /// Turn the edit mode on or off; `edge` is the panel's current one.
    pub fn set_editing(&mut self, env: &mut Env, on: bool) {
        if on == self.edit.is_some() {
            return;
        }
        // The widget under the pointer hears that it left (e.g. magnified icons shrink).
        let cfg = &env.config.panel;
        let (thickness, magnify, room) = (self.thickness(cfg.edge), self.magnify(cfg), self.room_px());
        if let Some(i) = self.hovered.take()
            && let (Some(w), Some(&rect)) = (self.widgets.get_mut(i), self.hit.get(i))
        {
            let mut ctx = Ctx {
                text: env.text,
                theme: &env.config.theme,
                scale: self.scale.factor(),
                horizontal: cfg.edge.is_horizontal(),
                inner: inner_side(cfg.edge),
                thickness,
                magnify,
                room,
            };
            w.pointer(&mut ctx, rect, PointerEvent::Leave);
        }
        self.edit = on.then(|| Edit::new(env.config.panel.edge));
        (self.hovered, self.pressed) = (None, None);
        // Editing a panel that hides: it stays until the editing ends.
        if on {
            self.show_now();
        } else if cfg.autohide && !self.inside {
            self.hide_at = Some(Instant::now() + HIDE_DELAY);
        }
        self.layer.set_keyboard_interactivity(self.interactivity());
        self.layer.commit();
        if self.configured {
            self.draw(env);
        }
    }

    /// Take the keyboard (while the application menu is open) or give it back.
    pub fn set_keyboard(&mut self, on: bool) {
        if self.keyboard != on {
            self.keyboard = on;
            self.layer.set_keyboard_interactivity(self.interactivity());
            self.layer.commit();
        }
    }

    /// Apply a reloaded config: new widgets and geometry, then redraw. A size change also
    /// brings a configure, which redraws again at the new size.
    /// Draw again (the windows changed), once the compositor has configured the panel.
    pub fn refresh(&mut self, env: &mut Env) {
        if self.configured {
            self.draw(env);
        }
    }

    pub fn reconfigure(&mut self, env: &mut Env, geom: Geometry, widgets: Vec<Box<dyn Widget>>) {
        self.widgets = widgets;
        // The edit mode stays on across the reloads its own changes cause.
        if self.edit.is_some() {
            self.edit = Some(Edit::new(env.config.panel.edge));
        }
        (self.hovered, self.pressed) = (None, None);
        self.hit.clear();
        if !env.config.panel.autohide {
            self.show_now();
        } else if self.hide_at.is_none() && self.shown > 0.0 && !self.inside {
            self.hide_at = Some(Instant::now() + HIDE_DELAY);
        }
        // A new geometry is drawn on its configure: the size, the room for magnified
        // icons or the edge drawn now would not match the surface yet.
        if !self.set_geometry(geom) && self.configured {
            self.draw(env);
        }
    }

    /// Integer scale from wl_surface; ignored when fractional scaling is in use.
    pub fn set_scale(&mut self, env: &mut Env, scale: i32) {
        if self.scale.set_integer(scale) && self.configured {
            self.draw(env);
        }
    }

    pub fn is_fractional(&self, obj: &WpFractionalScaleV1) -> bool {
        self.scale.is(obj)
    }

    /// Preferred scale in 1/120 units (from wp_fractional_scale_v1).
    pub fn set_scale120(&mut self, env: &mut Env, scale120: u32) {
        if self.scale.set(scale120) && self.configured {
            self.draw(env);
        }
    }

    /// Logical size as configured.
    pub fn logical_size(&self) -> (u32, u32) {
        self.size
    }

    pub fn configure(&mut self, env: &mut Env, size: (u32, u32)) {
        // labwc re-sends the same configure after our commits; only redraw on a change.
        if self.configured && size == self.size && !self.geom_sent {
            return;
        }
        self.geom_sent = false;
        let first = !self.configured;
        self.size = size;
        self.configured = true;
        if first && env.config.panel.autohide && !self.inside {
            self.hide_at = Some(Instant::now() + FIRST_HIDE);
        }
        self.draw(env);
    }

    /// Earliest time any widget wants to update, or the panel to fade.
    pub fn next_update(&self) -> Option<Instant> {
        let own = [self.hide_at, self.fade.map(|f| f.last + FADE_STEP)];
        self.widgets
            .iter()
            .filter_map(|w| w.next_update())
            .chain(own.into_iter().flatten())
            .min()
    }

    /// Whether the panel waits to hide or fades (the shell's timer must run for it).
    pub fn fading(&self) -> bool {
        self.hide_at.is_some() || self.fade.is_some()
    }

    /// Hidden by autohide: only the strip at the screen edge takes the pointer.
    fn hidden(&self) -> bool {
        self.shown <= 0.0 && self.fade.is_none()
    }

    /// Show the panel at once (autohide off, editing).
    fn show_now(&mut self) {
        self.hide_at = None;
        self.fade = None;
        if self.shown < 1.0 {
            self.shown = 1.0;
            self.apply_alpha();
        }
    }

    /// Start fading towards `to`, from where the panel is now.
    fn fade_to(&mut self, to: f32, now: Instant) {
        if self.fade.map_or(self.shown, |f| f.to) == to {
            return;
        }
        self.fade = Some(Fade {
            from: self.shown,
            to,
            start: now,
            last: now,
        });
        log::debug!("panel fades {}", if to > 0.0 { "in" } else { "out" });
    }

    /// The surface's opacity for `self.shown` (committed with the next commit, made here).
    fn apply_alpha(&self) {
        if let Some(a) = &self.alpha {
            a.set_multiplier((self.shown.clamp(0.0, 1.0) as f64 * f64::from(u32::MAX)) as u32);
            self.layer.wl_surface().commit();
        }
    }

    /// The autohide timers: start fading out when due (not while `busy`: a menu of the
    /// panel is open), and step a fade. True when the panel must be drawn again.
    fn autohide_step(&mut self, now: Instant, busy: bool) -> bool {
        if let Some(at) = self.hide_at
            && at <= now
        {
            if self.inside {
                self.hide_at = None;
            } else if busy || self.keyboard || self.pressed.is_some() || self.edit.is_some() {
                self.hide_at = Some(now + HIDE_DELAY);
            } else {
                self.hide_at = None;
                self.fade_to(0.0, now);
            }
        }
        let Some(mut f) = self.fade else { return false };
        if f.last + FADE_STEP > now && f.start != now {
            return false;
        }
        let t = (now.duration_since(f.start).as_secs_f32() / FADE_TIME.as_secs_f32()).min(1.0);
        // Ease out: quick at first, settling softly.
        let eased = 1.0 - (1.0 - t) * (1.0 - t);
        let before = self.shown;
        self.shown = f.from + (f.to - f.from) * eased;
        f.last = now;
        self.fade = (t < 1.0).then_some(f);
        if t >= 1.0 {
            self.shown = f.to;
            log::debug!("panel {}", if f.to > 0.0 { "shown" } else { "hidden" });
        }
        if self.alpha.is_some() {
            self.apply_alpha();
            // The input region changes only when hidden or shown again.
            t >= 1.0 || before <= 0.0
        } else {
            // Without the alpha modifier: no fade, the panel is drawn or not.
            (before > 0.0) != (self.shown > 0.0) || t >= 1.0
        }
    }

    /// The wall clock jumped (resume, NTP, manual change): refresh every time-based widget
    /// now instead of waiting for its old timer, and redraw.
    pub fn time_changed(&mut self, env: &mut Env, now: Instant) {
        for w in &mut self.widgets {
            if w.next_update().is_some() {
                w.update(now);
            }
        }
        if self.configured {
            self.draw(env);
        }
    }

    /// Let due widgets update; redraw when any changed. `busy`: a menu of this panel is
    /// open (it does not hide then).
    pub fn update(&mut self, env: &mut Env, now: Instant, busy: bool) {
        if self.autohide_step(now, busy) && self.configured {
            self.draw(env);
            return;
        }
        let mut changed = Vec::new();
        for (i, w) in self.widgets.iter_mut().enumerate() {
            if w.next_update().is_some_and(|t| t <= now) && w.update(now) {
                changed.push(i);
            }
        }
        if !changed.is_empty() && self.configured {
            self.redraw(env, Some(&changed));
        }
    }

    /// Draw everything and damage the whole surface.
    /// A pointer event on the panel (position in logical px of the panel surface).
    pub fn pointer(&mut self, env: &mut Env, kind: &PointerEventKind, pos: (f64, f64)) -> Option<PanelOut> {
        let f = self.scale.factor();
        let (x, y) = ((pos.0 * f64::from(f)) as f32, (pos.1 * f64::from(f)) as f32);
        match kind {
            PointerEventKind::Enter { .. } => {
                self.inside = true;
                self.hide_at = None;
                if env.config.panel.autohide {
                    self.fade_to(1.0, Instant::now());
                }
            }
            PointerEventKind::Leave { .. } => {
                self.inside = false;
                if env.config.panel.autohide && self.edit.is_none() {
                    self.hide_at = Some(Instant::now() + HIDE_DELAY);
                }
            }
            _ => {}
        }
        if self.edit.is_some() {
            return self.edit_pointer(env, kind, (x, y));
        }
        let under = self.hit.iter().position(|r| {
            r.w > 0 && x >= r.x as f32 && x < (r.x + r.w) as f32 && y >= r.y as f32 && y < (r.y + r.h) as f32
        });
        let button = |b: u32| match b {
            0x110 => Some(Button::Left),
            0x111 => Some(Button::Right),
            0x112 => Some(Button::Middle),
            _ => None,
        };
        let mut events: Vec<(usize, PointerEvent)> = Vec::new();
        let mut scroll = None;
        match kind {
            PointerEventKind::Leave { .. } => {
                if let Some(i) = self.hovered.take() {
                    events.push((i, PointerEvent::Leave));
                }
                self.pressed = None;
            }
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                // While pressed, the pressed widget keeps the pointer.
                let target = self.pressed.or(under);
                if target != self.hovered {
                    if let Some(i) = self.hovered {
                        events.push((i, PointerEvent::Leave));
                    }
                    if let Some(i) = target {
                        events.push((i, PointerEvent::Enter));
                    }
                    self.hovered = target;
                }
                if let Some(i) = target {
                    events.push((i, PointerEvent::Motion { x, y }));
                }
            }
            PointerEventKind::Press { button: b, .. } => {
                if let (Some(i), Some(button)) = (under, button(*b)) {
                    self.pressed = Some(i);
                    events.push((i, PointerEvent::Press { button, x, y }));
                } else if under.is_none() && button(*b) == Some(Button::Right) {
                    // The panel's own menu on its empty ends.
                    return Some(PanelOut::Widget(PanelRequest {
                        request: jantar_ui::Request::PanelMenu { x: x / f, y: y / f },
                        widget: (pos.0, pos.1, 1.0, 1.0),
                    }));
                }
            }
            PointerEventKind::Release { button: b, .. } => {
                if let (Some(i), Some(button)) = (self.pressed.take(), button(*b)) {
                    events.push((i, PointerEvent::Release { button, x, y }));
                    if under != Some(i) {
                        events.push((i, PointerEvent::Leave));
                        self.hovered = under;
                        if let Some(u) = under {
                            events.push((u, PointerEvent::Enter));
                        }
                    }
                }
            }
            PointerEventKind::Axis { vertical, .. } => {
                let steps = crate::shell::scroll_steps(&mut self.scroll_rest, vertical);
                if let (Some(i), true) = (under, steps != 0) {
                    scroll = Some((i, steps));
                }
            }
        }
        if events.is_empty() && scroll.is_none() {
            return None;
        }
        let cfg = &env.config.panel;
        let mut ctx = Ctx {
            text: env.text,
            theme: &env.config.theme,
            scale: f,
            horizontal: cfg.edge.is_horizontal(),
            inner: inner_side(cfg.edge),
            thickness: self.thickness(cfg.edge),
            magnify: self.magnify(cfg),
            room: self.room_px(),
        };
        let mut changed = Vec::new();
        let mut out = None;
        let events = events.into_iter().map(|(i, ev)| (i, Some(ev)));
        for (i, ev) in events.chain(scroll.map(|(i, _)| (i, None))) {
            let (Some(w), Some(&rect)) = (self.widgets.get_mut(i), self.hit.get(i)) else {
                continue;
            };
            let right = matches!(
                ev,
                Some(PointerEvent::Press {
                    button: Button::Right,
                    ..
                })
            );
            let mut r = match ev {
                Some(ev) => w.pointer(&mut ctx, rect, ev),
                None => w.scroll(&mut ctx, rect, scroll.map_or(0, |(_, s)| s)),
            };
            // A right click a widget has no menu for opens the panel's menu.
            if right && r.request.is_none() {
                r.request = Some(jantar_ui::Request::PanelMenu { x: x / f, y: y / f });
            }
            if r.redraw && !changed.contains(&i) {
                changed.push(i);
            }
            if let Some(request) = r.request {
                let l = |v: u32| f64::from(v) / f64::from(f);
                out = Some(PanelOut::Widget(PanelRequest {
                    request,
                    widget: (l(rect.x), l(rect.y), l(rect.w), l(rect.h)),
                }));
            }
        }
        if !changed.is_empty() {
            self.redraw(env, Some(&changed));
        }
        out
    }

    /// The bar in logical px of the surface: without the room for magnified icons.
    fn bar_logical(&self, edge: Edge) -> UiRect {
        let (w, h) = self.size;
        let r = self.geom.room;
        match edge {
            Edge::Bottom => UiRect {
                x: 0,
                y: r.min(h),
                w,
                h: h.saturating_sub(r),
            },
            Edge::Top => UiRect {
                x: 0,
                y: 0,
                w,
                h: h.saturating_sub(r),
            },
            Edge::Left => UiRect {
                x: 0,
                y: 0,
                w: w.saturating_sub(r),
                h,
            },
            Edge::Right => UiRect {
                x: r.min(w),
                y: 0,
                w: w.saturating_sub(r),
                h,
            },
        }
    }

    /// The panel's thickness (logical px): the bar's.
    fn thickness(&self, edge: Edge) -> u32 {
        let b = self.bar_logical(edge);
        if edge.is_horizontal() { b.h } else { b.w }
    }

    /// Magnification for the widgets, when on and there is room for it (not while editing).
    fn magnify(&self, cfg: &PanelConfig) -> Option<jantar_ui::Magnify> {
        let m = &cfg.magnify;
        (self.geom.room > 0 && self.edit.is_none()).then(|| jantar_ui::Magnify {
            scale: m.scale.get(),
            range: m.range.get(),
            room: self.scale.to_device()(self.geom.room),
        })
    }

    /// Pointer input only on the bar and the launcher's logo: clicks in the transparent
    /// room go through. A hidden panel takes the pointer only at the screen edge.
    fn set_input(&mut self, env: &Env, bar: UiRect) {
        let want = if self.hidden() {
            let b = bar;
            let r = REVEAL.min(b.w).min(b.h);
            Some(vec![match env.config.panel.edge {
                Edge::Bottom => UiRect {
                    y: b.y + b.h - r,
                    h: r,
                    ..b
                },
                Edge::Top => UiRect { h: r, ..b },
                Edge::Left => UiRect { w: r, ..b },
                Edge::Right => UiRect {
                    x: b.x + b.w - r,
                    w: r,
                    ..b
                },
            }])
        } else {
            (self.geom.room > 0).then(|| std::iter::once(bar).chain(self.reach).collect())
        };
        if want == self.input {
            return;
        }
        let surface = self.layer.wl_surface();
        match &want {
            Some(rects) => match Region::new(&env.globals.compositor) {
                Ok(region) => {
                    for b in rects {
                        region.add(b.x as i32, b.y as i32, b.w as i32, b.h as i32);
                    }
                    surface.set_input_region(Some(region.wl_region()));
                }
                Err(e) => log::warn!("panel: no input region: {e}"),
            },
            None => surface.set_input_region(None),
        }
        self.input = want;
    }

    /// The wallpaper behind the panel changed (None: a plain color, or blur is off);
    /// `output` is the output's logical size.
    pub fn set_backdrop(&mut self, env: &mut Env, backdrop: Option<SharedBackdrop>, output: (u32, u32)) {
        let new = backdrop.map(|b| (b, output));
        let same = match (&self.backdrop, &new) {
            (Some((a, ao)), Some((b, bo))) => std::rc::Rc::ptr_eq(a, b) && ao == bo,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some((b, _)) = &new {
            log::debug!(
                "panel backdrop {}x{} of {}x{}",
                b.size.0,
                b.size.1,
                b.full.0,
                b.full.1
            );
        }
        self.backdrop = new;
        self.blurred = None;
        if self.configured && env.config.panel.blur.get() > 0 {
            self.draw(env);
        }
    }

    /// Paint the blurred wallpaper under the bar (`path`, device px). False when there is
    /// nothing to blur.
    fn paint_backdrop(&mut self, pm: &mut Pixmap, path: &tiny_skia::Path, blur: u32) -> bool {
        let Some((b, out)) = &self.backdrop else {
            return false;
        };
        if out.0 == 0 || out.1 == 0 || b.size.0 == 0 || b.size.1 == 0 {
            return false;
        }
        // Small-copy px per logical px of the output.
        let (rx, ry) = (b.size.0 as f32 / out.0 as f32, b.size.1 as f32 / out.1 as f32);
        let radius = ((blur as f32 * rx).round() as usize).max(1);
        if self.blurred.as_ref().is_none_or(|(r, _)| *r != radius) {
            let mut data = b.rgba.clone();
            crate::render::box_blur(&mut data, b.size.0 as usize, b.size.1 as usize, radius);
            self.blurred = tiny_skia::IntSize::from_wh(b.size.0, b.size.1)
                .and_then(|size| Pixmap::from_vec(data, size))
                .map(|p| (radius, p));
        }
        let Some((_, small)) = &self.blurred else {
            return false;
        };
        let f = self.scale.factor();
        let (ox, oy) = self.origin(*out);
        // Small px -> panel device px: back to the output's logical px, then onto the panel.
        let transform = Transform::from_row(f / rx, 0.0, 0.0, f / ry, -(ox as f32) * f, -(oy as f32) * f);
        let shader = Pattern::new(
            small.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Bilinear,
            1.0,
            transform,
        );
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        pm.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
        true
    }

    /// The transparent room in physical px.
    fn room_px(&self) -> u32 {
        self.scale.to_device()(self.geom.room)
    }

    /// Pointer events in edit mode: they go to the edit state, not to the widgets.
    fn edit_pointer(&mut self, env: &mut Env, kind: &PointerEventKind, pos: (f32, f32)) -> Option<PanelOut> {
        let f = self.scale.factor();
        let thickness = self.thickness(env.config.panel.edge);
        let edit = self.edit.as_mut()?;
        let rects = &self.hit;
        let mut out = None;
        let redraw = match kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => edit.motion(rects, f, pos),
            PointerEventKind::Leave { .. } => edit.leave(),
            PointerEventKind::Press { button: 0x110, .. } => edit.press(rects, f, pos, thickness),
            // The panel menu ("Done editing", the settings) works in edit mode too.
            PointerEventKind::Press { button: 0x111, .. } => {
                return Some(PanelOut::Widget(PanelRequest {
                    request: jantar_ui::Request::PanelMenu {
                        x: pos.0 / f,
                        y: pos.1 / f,
                    },
                    widget: (f64::from(pos.0 / f), f64::from(pos.1 / f), 1.0, 1.0),
                }));
            }
            PointerEventKind::Release { button: 0x110, .. } => {
                out = edit.release(rects, f, pos).map(PanelOut::Edit);
                true
            }
            _ => false,
        };
        if redraw && self.configured {
            self.draw(env);
        }
        out
    }

    pub fn draw(&mut self, env: &mut Env) {
        self.redraw(env, None);
    }

    /// Draw the panel. With `changed`, only those widgets' areas are reported as damaged,
    /// as long as the layout stayed the same (e.g. the clock text kept its width).
    fn redraw(&mut self, env: &mut Env, changed: Option<&[usize]>) {
        let cfg = &env.config.panel;
        let theme = &env.config.theme;
        let (w, h) = self.size;
        let f = self.scale.factor();
        // Logical -> device pixels.
        let px = self.scale.to_device();
        let Some(mut pm) = Pixmap::new(px(w), px(h)) else {
            return;
        };
        // The bar: the surface without the transparent room for magnified icons.
        let lb = self.bar_logical(cfg.edge);
        let bar = UiRect {
            x: px(lb.x),
            y: px(lb.y),
            w: px(lb.x + lb.w) - px(lb.x),
            h: px(lb.y + lb.h) - px(lb.y),
        };
        let bg = theme.background;
        let alpha = (f32::from(bg.a) * cfg.opacity.get()).round() as u8;
        let (bx, by, bw, bh) = (bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32);
        let radius = (cfg.radius.get() as f32 * f).min(bw.min(bh) / 2.0);
        let path = if radius > 0.0 {
            render::rounded_path(bx, by, bw, bh, radius)
        } else {
            Rect::from_xywh(bx, by, bw, bh).map(tiny_skia::PathBuilder::from_rect)
        };
        if let Some(path) = path {
            // Blurred wallpaper under the panel's color, which then covers less of it:
            // at full opacity nothing of the blur would show.
            let blurred = cfg.blur.get() > 0 && self.paint_backdrop(&mut pm, &path, cfg.blur.get());
            let alpha = if blurred {
                (f32::from(alpha) * BLUR_TINT).round() as u8
            } else {
                alpha
            };
            let mut paint = Paint::default();
            paint.set_color_rgba8(bg.r, bg.g, bg.b, alpha);
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }

        // Accent line on the side facing the screen center (inside the rounded corners).
        let line = (2.0 * f).round().max(1.0);
        let rect = match cfg.edge {
            Edge::Bottom => Rect::from_xywh(bx + radius, by, bw - 2.0 * radius, line),
            Edge::Top => Rect::from_xywh(bx + radius, by + bh - line, bw - 2.0 * radius, line),
            Edge::Left => Rect::from_xywh(bx + bw - line, by + radius, line, bh - 2.0 * radius),
            Edge::Right => Rect::from_xywh(bx, by + radius, line, bh - 2.0 * radius),
        };
        if let Some(rect) = rect.filter(|_| cfg.line) {
            let mut paint = Paint::default();
            let a = theme.accent;
            paint.set_color_rgba8(a.r, a.g, a.b, a.a);
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }

        // Widgets along the main axis.
        let horizontal = cfg.edge.is_horizontal();
        let (main, cross) = if horizontal { (lb.w, lb.h) } else { (lb.h, lb.w) };
        let mut ctx = Ctx {
            text: env.text,
            theme,
            scale: f,
            horizontal,
            thickness: cross,
            inner: inner_side(cfg.edge),
            magnify: self.magnify(cfg),
            room: self.room_px(),
        };
        let mut sizes: Vec<Size> = self.widgets.iter_mut().map(|wd| wd.size(&mut ctx)).collect();
        let mut room = main;
        if self.edit.is_some() {
            // Every widget can be seen and grabbed, even an empty one; the end buttons
            // get their own room.
            for s in &mut sizes {
                if matches!(s, Size::Fixed(0) | Size::UpTo(0)) {
                    *s = Size::Fixed(cross);
                }
            }
            room = main.saturating_sub(Edit::controls_len(cross) + SPACING);
        }
        let slots = layout(&sizes, room, PADDING, SPACING);
        let mut rects = Vec::with_capacity(slots.len());
        for (wd, (start, len)) in self.widgets.iter_mut().zip(slots) {
            if len == 0 {
                rects.push(UiRect::default());
                continue;
            }
            // Round both ends so neighbouring widgets never overlap or leave gaps.
            let (a, b) = (px(start), px(start + len));
            let r = if horizontal {
                UiRect {
                    x: a,
                    y: bar.y,
                    w: b - a,
                    h: bar.h,
                }
            } else {
                UiRect {
                    x: bar.x,
                    y: a,
                    w: bar.w,
                    h: b - a,
                }
            };
            wd.draw(&mut ctx, &mut pm, r);
            rects.push(r);
        }
        if let Some(edit) = self.edit.as_mut() {
            let start = px(room).saturating_sub(px(PADDING));
            edit.place(bar, start);
            edit.draw(&mut pm, theme, &rects, f);
            if log::log_enabled!(log::Level::Debug) {
                let list: Vec<String> = rects
                    .iter()
                    .map(|r| format!("{},{},{},{}", r.x, r.y, r.w, r.h))
                    .collect();
                log::debug!("panel edit layout: {}", list.join(" "));
            }
            // The thickness being dragged to, in the middle of the panel.
            if let Some(t) = edit.dragged_thickness() {
                let label = format!("{t} px");
                let st = jantar_ui::Style {
                    font: &theme.font,
                    px: theme.font_size.get() as f32 * f,
                    color: theme.foreground,
                };
                let (tw, th) = ctx.text.measure(&label, &st);
                // On the bar, not over the transparent room.
                let x = bar.x as i32 + (bar.w as i32 - tw as i32) / 2;
                let y = bar.y as i32 + (bar.h as i32 - th as i32) / 2;
                ctx.text.draw(&mut pm, &label, &st, x, y, bar);
            }
        }
        if self.edit.is_none() && rects != self.hit && log::log_enabled!(log::Level::Debug) {
            let list: Vec<String> = self
                .widgets
                .iter()
                .zip(&rects)
                .map(|(w, r)| format!("{}:{},{},{},{}", w.name(), r.x, r.y, r.w, r.h))
                .collect();
            log::debug!("panel layout: {}", list.join(" "));
        }
        self.hit.clone_from(&rects);
        // The launcher's logo reaching out of the bar takes clicks there too.
        self.reach = None;
        let reach = launcher_room(cfg).min(self.geom.room);
        if self.edit.is_none()
            && reach > 0
            && let Some(i) = self.widgets.iter().position(|w| w.name() == "launcher")
            && let Some(r) = self.hit.get_mut(i).filter(|r| r.w > 0)
        {
            let l = |v: u32| (v as f32 / f).round() as u32;
            let (x, y, w, h) = (l(r.x), l(r.y), l(r.w), l(r.h));
            let out = match cfg.edge {
                Edge::Bottom => UiRect {
                    x,
                    y: lb.y - reach,
                    w,
                    h: reach,
                },
                Edge::Top => UiRect {
                    x,
                    y: lb.y + lb.h,
                    w,
                    h: reach,
                },
                Edge::Left => UiRect {
                    x: lb.x + lb.w,
                    y,
                    w: reach,
                    h,
                },
                Edge::Right => UiRect {
                    x: lb.x - reach,
                    y,
                    w: reach,
                    h,
                },
            };
            let dev = UiRect {
                x: px(out.x),
                y: px(out.y),
                w: px(out.x + out.w) - px(out.x),
                h: px(out.y + out.h) - px(out.y),
            };
            *r = union(*r, dev);
            self.reach = Some(out);
        }
        self.set_input(env, lb);
        let damage: Vec<UiRect> = match changed {
            // Magnified icons reach outside their widget's rect: damage everything.
            Some(idx) if rects == self.rects && self.geom.room == 0 => {
                idx.iter().filter_map(|&i| rects.get(i).copied()).collect()
            }
            _ => Vec::new(),
        };
        // Forget the layout until this frame is really on screen; a failed present must
        // lead to full damage next time.
        self.rects.clear();

        let len = (pm.width() * pm.height() * 4) as usize;
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new(len, &env.globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::error!("panel: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        // Hidden by autohide where the surface cannot fade: nothing shows.
        if self.alpha.is_none() && self.shown <= 0.0 {
            pm.fill(tiny_skia::Color::TRANSPARENT);
        }
        let target = self.scale.target((w, h));
        if !render::present(pool, self.format, self.layer.wl_surface(), &pm, target, &damage) {
            return;
        }
        self.rects = rects;
        log::debug!(
            "panel drawn {w}x{h} scale {f} buffer {}x{}, damage {}{}",
            pm.width(),
            pm.height(),
            if damage.is_empty() {
                "full".to_owned()
            } else {
                damage
                    .iter()
                    .map(|r| format!("{}x{}+{}+{}", r.w, r.h, r.x, r.y))
                    .collect::<Vec<_>>()
                    .join(" ")
            },
            if self.scale.is_fractional() {
                " (fractional)"
            } else {
                ""
            }
        );
    }
}

/// The smallest rect holding both.
fn union(a: UiRect, b: UiRect) -> UiRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    UiRect {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(edge: Edge, length: Length, align: Align) -> PanelConfig {
        PanelConfig {
            edge,
            length,
            align,
            // Without the headroom magnified icons and the launcher's logo need (tested
            // on their own).
            magnify: jantar_config::Magnify {
                enabled: false,
                ..jantar_config::Magnify::default()
            },
            widgets: vec!["clock".into()],
            ..PanelConfig::default()
        }
    }

    #[test]
    fn launcher_logo_room() {
        let mut c = cfg(Edge::Bottom, Length::Percent(100.0), Align::Center);
        c.widgets = vec!["launcher".into()];
        // 52 px logo, 4 px from the screen edge, on a 40 px panel: 16 px above it.
        let g = geometry(&c, OUT);
        assert_eq!((g.height, g.room, g.exclusive_zone), (56, 16, 40));
        // A logo that fits needs no room.
        c.widget.launcher.size = jantar_config::Bounded::new(30);
        assert_eq!(geometry(&c, OUT).room, 0);
    }

    #[test]
    fn autohide_leaves_the_room_to_windows() {
        let mut c = cfg(Edge::Left, Length::Percent(100.0), Align::Center);
        c.autohide = true;
        let g = geometry(&c, OUT);
        assert_eq!((g.width, g.exclusive_zone), (40, 0));
    }

    #[test]
    fn union_of_rects() {
        let a = UiRect {
            x: 10,
            y: 16,
            w: 60,
            h: 40,
        };
        let b = UiRect {
            x: 10,
            y: 0,
            w: 60,
            h: 16,
        };
        assert_eq!(
            union(a, b),
            UiRect {
                x: 10,
                y: 0,
                w: 60,
                h: 56
            }
        );
    }

    const OUT: (u32, u32) = (1920, 1080);

    #[test]
    fn full_width_bottom() {
        let g = geometry(&cfg(Edge::Bottom, Length::Percent(100.0), Align::Center), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!((g.width, g.height), (0, 40));
        assert_eq!(g.exclusive_zone, 40);
    }

    #[test]
    fn full_height_left() {
        let g = geometry(&cfg(Edge::Left, Length::Percent(100.0), Align::Center), OUT);
        assert_eq!(g.anchor, Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM);
        assert_eq!((g.width, g.height), (40, 0));
    }

    #[test]
    fn half_width_centered_top() {
        let g = geometry(&cfg(Edge::Top, Length::Percent(50.0), Align::Center), OUT);
        assert_eq!(g.anchor, Anchor::TOP);
        assert_eq!((g.width, g.height), (960, 40));
    }

    #[test]
    fn pixels_aligned_end_right() {
        let g = geometry(&cfg(Edge::Right, Length::Px(600), Align::End), OUT);
        // Not a corner anchor: the exclusive zone must stay effective.
        assert_eq!(g.anchor, Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM);
        assert_eq!((g.width, g.height), (40, 0));
        assert_eq!(g.margin, (480, 0, 0, 0));
        assert_eq!(g.exclusive_zone, 40);
    }

    #[test]
    fn half_width_aligned_start_bottom() {
        let g = geometry(&cfg(Edge::Bottom, Length::Percent(50.0), Align::Start), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(g.width, 0);
        assert_eq!(g.margin, (0, 960, 0, 0));
    }

    #[test]
    fn pixels_longer_than_edge_stretch() {
        let g = geometry(&cfg(Edge::Bottom, Length::Px(5000), Align::Start), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(g.width, 0);
    }
}

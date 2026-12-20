//! Notifications on screen: one layer surface in a corner of the main monitor, with the
//! notifications stacked in it. A click on a notification runs its "default" action and
//! closes it, × closes it, an action button runs that action. A notification under the
//! pointer does not expire.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use jantar_config::{Corner, Notifications as Settings, Theme};
use jantar_ui::{Rect, Text};
use smithay_client_toolkit::{
    reexports::client::{
        QueueHandle,
        protocol::{wl_output::WlOutput, wl_shm::Format, wl_surface::WlSurface},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};

use crate::notifications::{Note, Reason, Reply};
use crate::render::{self, Target};
use crate::shell::{Globals, Shell};
use crate::widgets::style;

/// Logical px.
const WIDTH: u32 = 360;
const PAD: u32 = 12;
const GAP: u32 = 8;
const ICON: u32 = 40;
const CLOSE: u32 = 18;
const BUTTON_H: u32 = 28;
/// The progress bar's thickness.
const BAR_H: u32 = 6;
const MARGIN: i32 = 12;
const SUMMARY_LINES: usize = 2;
const BODY_LINES: usize = 5;
/// After the pointer leaves a notification, it stays at least this long.
const LINGER: Duration = Duration::from_secs(2);

struct Shown {
    note: Note,
    /// When it expires (None: until closed).
    deadline: Option<Instant>,
    /// Laid out at the last layout (logical px, in the surface).
    top: u32,
    height: u32,
    summary: Vec<String>,
    body: Vec<String>,
    /// Action buttons (not "default"): the action's index in the note, x, width.
    buttons: Vec<(usize, u32, u32)>,
    /// The progress bar's top, from the card's top (None: no bar).
    bar: Option<u32>,
    icon: Option<(u32, Option<Pixmap>)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    Body,
    Close,
    Button(usize),
}

pub struct Bubbles {
    surface: Option<LayerSurface>,
    output: Option<WlOutput>,
    /// Integer buffer scale (the output's scale, rounded up).
    scale: i32,
    pool: Option<SlotPool>,
    format: Format,
    shown: Vec<Shown>,
    waiting: VecDeque<Note>,
    /// Logical size asked for, and whether the compositor configured it.
    size: (u32, u32),
    configured: bool,
    hovered: Option<(usize, Part)>,
    /// Where the pointer is on the surface (None: not on it).
    pointer: Option<(f64, f64)>,
    /// The icon theme, shared with the panel's widgets.
    icons: crate::widgets::IconTheme,
}

impl Bubbles {
    pub fn new(globals: &Globals, icons: crate::widgets::IconTheme) -> Self {
        Self {
            surface: None,
            output: None,
            scale: 1,
            pool: None,
            format: render::pick_format(&globals.shm),
            shown: Vec::new(),
            waiting: VecDeque::new(),
            size: (0, 0),
            configured: false,
            hovered: None,
            pointer: None,
            icons,
        }
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.surface.as_ref().is_some_and(|s| s.wl_surface() == surface)
    }

    /// Some notification's id (to close them all).
    pub fn first_id(&self) -> Option<u32> {
        self.shown
            .first()
            .map(|s| s.note.id)
            .or_else(|| self.waiting.front().map(|n| n.id))
    }

    /// Show `note` (or update the one with its id) on `output`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        settings: &Settings,
        output: (&WlOutput, u32),
        note: Note,
    ) {
        let deadline = deadline(&note, settings);
        if let Some(s) = self.shown.iter_mut().find(|s| s.note.id == note.id) {
            // Progress updates come often: the icon is drawn again only when it changed.
            if s.note.icon != note.icon || s.note.image != note.image {
                s.icon = None;
            }
            s.note = note;
            s.deadline = deadline;
        } else if let Some(w) = self.waiting.iter_mut().find(|w| w.id == note.id) {
            *w = note;
        } else if self.shown.len() < settings.max_visible.get() as usize {
            self.shown.push(Shown::new(note, deadline));
        } else {
            self.waiting.push_back(note);
        }
        self.update(globals, qh, text, theme, settings, Some(output));
    }

    /// Close notification `id`; true when it was there.
    pub fn close(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        settings: &Settings,
        id: u32,
    ) -> bool {
        let before = self.shown.len() + self.waiting.len();
        self.shown.retain(|s| s.note.id != id);
        self.waiting.retain(|w| w.id != id);
        if before == self.shown.len() + self.waiting.len() {
            return false;
        }
        self.update(globals, qh, text, theme, settings, None);
        true
    }

    /// The surface went (closed by the compositor, its output gone, or the corner
    /// changed); [`Self::refresh`] makes a new one.
    pub fn closed(&mut self) {
        self.surface = None;
        self.output = None;
        self.pool = None;
        self.configured = false;
        self.size = (0, 0);
        self.pointer = None;
        self.hovered = None;
    }

    pub fn is_on(&self, output: &WlOutput) -> bool {
        self.output.as_ref() == Some(output)
    }

    /// Lay out and show again (on `output`), e.g. after [`Self::closed`].
    pub fn refresh(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        settings: &Settings,
        output: Option<(&WlOutput, u32)>,
    ) {
        self.update(globals, qh, text, theme, settings, output);
    }

    /// The earliest expiry.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.shown
            .iter()
            .enumerate()
            .filter(|(i, _)| self.hovered.is_none_or(|(h, _)| h != *i))
            .filter_map(|(_, s)| s.deadline)
            .min()
    }

    /// Notifications expired at `now` (not the one under the pointer).
    pub fn expired(&self, now: Instant) -> Vec<u32> {
        self.shown
            .iter()
            .enumerate()
            .filter(|(i, s)| {
                self.hovered.is_none_or(|(h, _)| h != *i) && s.deadline.is_some_and(|d| d <= now)
            })
            .map(|(_, s)| s.note.id)
            .collect()
    }

    /// Lay out, resize or create the surface, or destroy it when nothing is shown.
    fn update(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        settings: &Settings,
        output: Option<(&WlOutput, u32)>,
    ) {
        // Waiting notifications move up into freed places.
        while self.shown.len() < settings.max_visible.get() as usize
            && let Some(note) = self.waiting.pop_front()
        {
            let deadline = deadline(&note, settings);
            self.shown.push(Shown::new(note, deadline));
        }
        if self.shown.is_empty() {
            if self.surface.take().is_some() {
                log::debug!("notifications hidden");
            }
            // The buffers go too: no memory while nothing is shown.
            self.pool = None;
            self.configured = false;
            self.size = (0, 0);
            return;
        }
        if let Some((out, scale120)) = output {
            self.scale = scale120.div_ceil(120).max(1) as i32;
            if self.output.as_ref() != Some(out) {
                // Another monitor became the main one: a new surface there.
                self.surface = None;
                self.output = Some(out.clone());
            }
        }
        let height = self.layout(text, theme);
        let size = (WIDTH, height);
        if self.pool.is_none() {
            match SlotPool::new(64 * 1024, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => log::error!("notifications: cannot create shm pool: {e}"),
            }
        }
        if self.surface.is_none() {
            let surface = globals.compositor.create_surface(qh);
            let layer = globals.layer_shell.create_layer_surface(
                qh,
                surface,
                Layer::Overlay,
                Some("jantar-notifications"),
                self.output.as_ref(),
            );
            let (anchor, margin) = match settings.corner {
                Corner::TopRight => (Anchor::TOP | Anchor::RIGHT, (MARGIN, MARGIN, 0, 0)),
                Corner::TopLeft => (Anchor::TOP | Anchor::LEFT, (MARGIN, 0, 0, MARGIN)),
                Corner::BottomRight => (Anchor::BOTTOM | Anchor::RIGHT, (0, MARGIN, MARGIN, 0)),
                Corner::BottomLeft => (Anchor::BOTTOM | Anchor::LEFT, (0, 0, MARGIN, MARGIN)),
            };
            layer.set_anchor(anchor);
            layer.set_margin(margin.0, margin.1, margin.2, margin.3);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.set_size(size.0, size.1);
            layer.commit();
            self.surface = Some(layer);
            self.configured = false;
            self.size = size;
            log::debug!(
                "notifications shown: {} ({}x{})",
                self.shown.len(),
                size.0,
                size.1
            );
        } else if size != self.size {
            self.size = size;
            if let Some(layer) = &self.surface {
                layer.set_size(size.0, size.1);
                layer.commit();
            }
        } else if self.configured {
            self.draw(text, theme);
        }
    }

    /// Place the notifications one under another; the total height (logical px).
    fn layout(&mut self, text: &mut Text, theme: &Theme) -> u32 {
        let st = style(theme, 1.0);
        let text_w = WIDTH - 2 * PAD - ICON - PAD - CLOSE;
        let mut top = 0;
        for s in &mut self.shown {
            s.summary = text.wrap(&s.note.summary, &st, text_w, SUMMARY_LINES);
            s.body = text.wrap(&s.note.body, &st, text_w + CLOSE, BODY_LINES);
            let line = jantar_ui::line_height(st.px);
            let lines = (s.summary.len() + s.body.len()).max(1) as u32;
            let mut h = PAD + (lines * line).max(ICON) + PAD;
            s.bar = s.note.progress.map(|_| {
                let y = h;
                h += BAR_H + PAD;
                y
            });
            // Buttons in a row, right-aligned.
            s.buttons.clear();
            let buttons: Vec<(usize, &str)> = (s.note.actions.iter().enumerate())
                .filter(|(_, (k, _))| k != "default")
                .map(|(i, (_, label))| (i, label.as_str()))
                .collect();
            if !buttons.is_empty() {
                let mut x = WIDTH - PAD;
                for (i, label) in buttons.into_iter().rev() {
                    let w = text.measure(label, &st).0 + 2 * PAD;
                    x = x.saturating_sub(w);
                    s.buttons.insert(0, (i, x, w));
                    x = x.saturating_sub(GAP);
                }
                h += BUTTON_H + PAD;
            }
            s.top = top;
            s.height = h;
            top += h + GAP;
        }
        // The cards moved: the one now under a still pointer is the hovered one (it must
        // not expire while being read).
        self.hovered = self.pointer.and_then(|p| self.hit(p));
        top.saturating_sub(GAP).max(1)
    }

    pub fn configure(&mut self, text: &mut Text, theme: &Theme, size: (u32, u32)) {
        if size.0 > 0 && size.1 > 0 {
            self.size = size;
        }
        self.configured = true;
        self.draw(text, theme);
    }

    fn draw(&mut self, text: &mut Text, theme: &Theme) {
        let Some(surface) = self.surface.as_ref().map(|l| l.wl_surface().clone()) else {
            return;
        };
        let f = self.scale as f32;
        let (w, h) = self.size;
        let px = |v: u32| (v as f32 * f).round() as u32;
        let Some(mut pm) = Pixmap::new(px(w), px(h)) else {
            return;
        };
        let st = style(theme, f);
        let line = jantar_ui::line_height(st.px) as i32;
        let mut icon_theme = self.icons.borrow_mut();
        let icons = icon_theme.get_or_insert_with(jantar_xdg::icons::Icons::new);
        for (i, s) in self.shown.iter_mut().enumerate() {
            let (x0, y0, bw, bh) = (0.0, px(s.top) as f32, px(WIDTH) as f32, px(s.height) as f32);
            let hovered = self.hovered.filter(|(j, _)| *j == i).map(|(_, p)| p);
            // Card: background, accent border (stronger for critical ones).
            if let Some(path) = render::rounded_path(x0 + 0.5, y0 + 0.5, bw - 1.0, bh - 1.0, 8.0 * f) {
                let bg = theme.background;
                let mut paint = Paint::default();
                paint.set_color_rgba8(bg.r, bg.g, bg.b, 245);
                paint.anti_alias = true;
                pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                let a = theme.accent;
                paint.set_color_rgba8(a.r, a.g, a.b, if s.note.critical { 255 } else { 150 });
                let stroke = Stroke {
                    width: if s.note.critical { 2.0 * f } else { f },
                    ..Stroke::default()
                };
                pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            let clip = Rect {
                x: 0,
                y: px(s.top),
                w: px(WIDTH),
                h: px(s.height),
            };
            // Icon.
            let icon_px = px(ICON);
            if s.icon.as_ref().is_none_or(|(size, _)| *size != icon_px) {
                let pixmap = s
                    .note
                    .image
                    .as_ref()
                    .and_then(|(w, h, rgba)| render::picture(*w, *h, rgba, icon_px))
                    .or_else(|| {
                        let name = s.note.icon.as_deref()?;
                        let scale = self.scale as u32;
                        // Themes such as Adwaita have some icons only as symbolic ones.
                        let path = icons.lookup(name, ICON, scale).or_else(|| {
                            (!name.ends_with("-symbolic") && !name.contains('/'))
                                .then(|| icons.lookup(&format!("{name}-symbolic"), ICON, scale))
                                .flatten()
                        })?;
                        jantar_xdg::icons::render(&path, icon_px)
                    });
                s.icon = Some((icon_px, pixmap));
            }
            let mut tx = px(PAD) as i32;
            if let Some((_, Some(icon))) = &s.icon {
                pm.draw_pixmap(
                    px(PAD) as i32,
                    (px(s.top) + px(PAD)) as i32,
                    icon.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
                tx += (px(ICON) + px(PAD)) as i32;
            }
            // Summary, then body (faded).
            let mut y = (px(s.top) + px(PAD)) as i32;
            for l in &s.summary {
                text.draw(&mut pm, l, &st, tx, y, clip);
                y += line;
            }
            let mut faded = style(theme, f);
            faded.color.a = (f32::from(faded.color.a) * 0.75) as u8;
            for l in &s.body {
                text.draw(&mut pm, l, &faded, tx, y, clip);
                y += line;
            }
            // ×, top right.
            let (cx, cy) = (
                px(WIDTH - PAD) as f32 - px(CLOSE) as f32 / 2.0,
                (px(s.top) + px(PAD)) as f32 + px(CLOSE) as f32 / 2.0,
            );
            let r = px(CLOSE) as f32 * 0.22;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - r, cy - r);
            pb.line_to(cx + r, cy + r);
            pb.move_to(cx + r, cy - r);
            pb.line_to(cx - r, cy + r);
            if let Some(path) = pb.finish() {
                let c = theme.foreground;
                let mut paint = Paint::default();
                paint.set_color_rgba8(
                    c.r,
                    c.g,
                    c.b,
                    if hovered == Some(Part::Close) { 255 } else { 150 },
                );
                paint.anti_alias = true;
                let stroke = Stroke {
                    width: 1.6 * f,
                    line_cap: tiny_skia::LineCap::Round,
                    ..Stroke::default()
                };
                pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
            // Progress: a track across the card, filled to the percentage.
            if let (Some(bar), Some(pct)) = (s.bar, s.note.progress) {
                let (bx, by, bw) = (px(PAD) as f32, px(s.top + bar) as f32, px(WIDTH - 2 * PAD) as f32);
                let bh = px(BAR_H) as f32;
                let a = theme.accent;
                let mut paint = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                paint.set_color_rgba8(a.r, a.g, a.b, 60);
                if let Some(path) = render::rounded_path(bx, by, bw, bh, bh / 2.0) {
                    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
                let fill = bw * f32::from(pct.min(100)) / 100.0;
                paint.set_color_rgba8(a.r, a.g, a.b, 255);
                if fill >= 1.0
                    && let Some(path) = render::rounded_path(bx, by, fill.max(bh), bh, bh / 2.0)
                {
                    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            // Action buttons.
            let by = s.top + s.height - PAD - BUTTON_H;
            for (k, (action, bx, bw)) in s.buttons.iter().enumerate() {
                let label = &s.note.actions[*action].1;
                let a = theme.accent;
                let mut paint = Paint::default();
                paint.set_color_rgba8(
                    a.r,
                    a.g,
                    a.b,
                    if hovered == Some(Part::Button(k)) { 140 } else { 70 },
                );
                paint.anti_alias = true;
                if let Some(path) = render::rounded_path(
                    px(*bx) as f32,
                    px(by) as f32,
                    px(*bw) as f32,
                    px(BUTTON_H) as f32,
                    5.0 * f,
                ) {
                    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                }
                let (lw, lh) = text.measure(label, &st);
                let lx = (px(*bx) + px(*bw).saturating_sub(lw) / 2) as i32;
                let ly = (px(by) + px(BUTTON_H).saturating_sub(lh) / 2) as i32;
                text.draw(&mut pm, label, &st, lx, ly, clip);
            }
        }
        let pool = match &mut self.pool {
            Some(p) => p,
            None => return,
        };
        render::present(
            pool,
            self.format,
            &surface,
            &pm,
            Target::BufferScale(self.scale),
            &[],
        );
    }

    /// The part of a notification at `pos` (logical px).
    fn hit(&self, pos: (f64, f64)) -> Option<(usize, Part)> {
        let (x, y) = (pos.0 as u32, pos.1 as u32);
        let i = self
            .shown
            .iter()
            .position(|s| y >= s.top && y < s.top + s.height)?;
        let s = &self.shown[i];
        let close_x = WIDTH - PAD - CLOSE;
        if x >= close_x && x < WIDTH - PAD + 4 && y < s.top + PAD + CLOSE + 4 {
            return Some((i, Part::Close));
        }
        let by = s.top + s.height - PAD - BUTTON_H;
        if y >= by
            && y < by + BUTTON_H
            && let Some(k) = s.buttons.iter().position(|(_, bx, bw)| x >= *bx && x < bx + bw)
        {
            return Some((i, Part::Button(k)));
        }
        Some((i, Part::Body))
    }

    /// The pointer over the surface (None: it left); redraws a changed hover.
    pub fn motion(&mut self, text: &mut Text, theme: &Theme, pos: Option<(f64, f64)>) {
        self.pointer = pos;
        let hovered = pos.and_then(|p| self.hit(p));
        if hovered == self.hovered {
            return;
        }
        // The one the pointer leaves stays a little longer.
        if let Some((i, _)) = self.hovered
            && hovered.is_none_or(|(j, _)| j != i)
            && let Some(s) = self.shown.get_mut(i)
            && let Some(d) = s.deadline.as_mut()
        {
            *d = (*d).max(Instant::now() + LINGER);
        }
        self.hovered = hovered;
        if self.configured {
            self.draw(text, theme);
        }
    }

    /// A left click at `pos`: what it asks for (the shell closes it and answers the program).
    pub fn click(&self, pos: (f64, f64)) -> Option<Reply> {
        let (i, part) = self.hit(pos)?;
        let note = &self.shown[i].note;
        Some(match part {
            Part::Close => Reply::Closed(note.id, Reason::Dismissed),
            Part::Button(k) => {
                let action = self.shown[i].buttons.get(k)?.0;
                Reply::Action(note.id, note.actions.get(action)?.0.clone())
            }
            Part::Body if note.actions.iter().any(|(k, _)| k == "default") => {
                Reply::Action(note.id, "default".into())
            }
            Part::Body => Reply::Closed(note.id, Reason::Dismissed),
        })
    }
}

impl Shown {
    fn new(note: Note, deadline: Option<Instant>) -> Self {
        Self {
            note,
            deadline,
            top: 0,
            height: 0,
            summary: Vec::new(),
            body: Vec::new(),
            buttons: Vec::new(),
            bar: None,
            icon: None,
        }
    }
}

fn deadline(note: &Note, settings: &Settings) -> Option<Instant> {
    let default = Duration::from_secs(u64::from(settings.timeout.get()));
    match note.timeout {
        None => Some(Instant::now() + default),
        Some(None) => None,
        Some(Some(d)) => Some(Instant::now() + d),
    }
}

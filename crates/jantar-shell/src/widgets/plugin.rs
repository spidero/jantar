//! A Lua plugin's widget: an icon and a text the plugin describes (see `plugins.rs`).
//! One plugin can be on several panels; each panel has its own widget. The plugin runs
//! in a thread of its own; the widget draws its last view and passes clicks on.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_config::Color;
use jantar_ui::{Button, Ctx, PointerEvent, Rect, Response, Size, Widget};
use jantar_xdg::icons::Icons;
use tiny_skia::{Pixmap, PixmapPaint, Transform};

use super::basic::{button_background, style};
use super::chart;
use crate::{plugins, render};

/// The icon theme, looked up only when a plugin shows an icon.
pub type IconTheme = Rc<RefCell<Option<Icons>>>;

pub struct PluginWidget {
    plugin: plugins::Shared,
    icons: IconTheme,
    hovered: bool,
    pressed: bool,
    /// The icon rendered: its name, size (physical px), colors (text, panel) and pixmap.
    icon: Option<(String, u32, IconColors, Option<Pixmap>)>,
}

/// What a one-color icon is drawn in: the color of the panel's text and of the panel.
pub type IconColors = (Color, Color);

/// Gaps (logical px): before the icon, between icon and text, after the text.
const PAD: u32 = 8;
const GAP: u32 = 6;

impl PluginWidget {
    pub fn new(plugin: plugins::Shared, icons: IconTheme) -> Self {
        Self {
            plugin,
            icons,
            hovered: false,
            pressed: false,
            icon: None,
        }
    }

    fn icon_size(thickness: u32) -> u32 {
        (thickness as f32 * 0.55).round() as u32
    }

    /// Logical widths of the graph and the meter after the text (0 when not shown).
    fn charts(view: &plugins::View, thickness: u32) -> (u32, u32) {
        let graph = if view.graph.len() >= 2 {
            (thickness as f32 * 1.6).round() as u32
        } else {
            0
        };
        let meter = if view.value.is_some() { thickness } else { 0 };
        (graph, meter)
    }

    fn icon(&mut self, name: &str, px: u32, on: IconColors) -> Option<&Pixmap> {
        if self
            .icon
            .as_ref()
            .is_none_or(|(n, s, c, _)| n != name || *s != px || *c != on)
        {
            let mut theme = self.icons.borrow_mut();
            let icons = theme.get_or_insert_with(Icons::new);
            let pm = icons
                .lookup_or_symbolic(name, px, 1)
                .and_then(|p| render::icon_on(&p, px, on.0, on.1));
            if pm.is_none() {
                log::debug!("plugin icon {name:?} not found");
            }
            self.icon = Some((name.to_owned(), px, on, pm));
        }
        self.icon.as_ref().and_then(|(_, _, _, p)| p.as_ref())
    }

    /// The icon's size (physical px) when it takes room: an icon the theme does not have
    /// takes none, unless the plugin shows nothing else (its place can still be clicked).
    fn icon_room(&mut self, view: &plugins::View, ctx: &Ctx) -> Option<u32> {
        let name = view.icon.as_ref()?;
        let px = (Self::icon_size(ctx.thickness) as f32 * ctx.scale).round() as u32;
        let found = self
            .icon(name, px, (ctx.theme.foreground, ctx.theme.background))
            .is_some();
        (found || only_icon(view)).then_some(px)
    }
}

/// Whether the plugin shows its icon and nothing beside it.
fn only_icon(view: &plugins::View) -> bool {
    view.text.is_empty() && view.graph.len() < 2 && view.value.is_none()
}

impl Widget for PluginWidget {
    fn name(&self) -> &'static str {
        "plugin"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let shared = Rc::clone(&self.plugin);
        let plugin = shared.borrow();
        let view = plugin.view();
        if view.hidden {
            return Size::Fixed(0);
        }
        if !ctx.horizontal {
            return Size::Fixed(ctx.thickness);
        }
        let icon = if self.icon_room(view, ctx).is_some() {
            Self::icon_size(ctx.thickness) + if view.text.is_empty() { 0 } else { GAP }
        } else {
            0
        };
        let (tw, _) = if view.text.is_empty() {
            (0, 0)
        } else {
            ctx.text.measure(&view.text, &style(ctx.theme, 1.0))
        };
        let (graph, meter) = Self::charts(view, ctx.thickness);
        let mut w = PAD + icon + tw;
        for part in [graph, meter] {
            if part > 0 {
                w += if w > PAD { GAP } else { 0 } + part;
            }
        }
        Size::Fixed(w + PAD)
    }

    fn draw(&mut self, ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect) {
        let view = self.plugin.borrow().view().clone();
        if view.hidden {
            return;
        }
        if self.hovered || self.pressed {
            button_background(ctx, pixmap, rect, if self.pressed { 110 } else { 56 });
        }
        let f = ctx.scale;
        let mut x = rect.x + (PAD as f32 * f).round() as u32;
        if let Some(px) = self.icon_room(&view, ctx)
            && let Some(name) = &view.icon
        {
            let (ix, iy) = if ctx.horizontal {
                (x, rect.y + rect.h.saturating_sub(px) / 2)
            } else {
                (
                    rect.x + rect.w.saturating_sub(px) / 2,
                    rect.y + rect.h.saturating_sub(px) / 2,
                )
            };
            let opacity = if view.dim { 0.45 } else { 1.0 };
            if let Some(pm) = self.icon(name, px, (ctx.theme.foreground, ctx.theme.background)) {
                let paint = PixmapPaint {
                    opacity,
                    ..PixmapPaint::default()
                };
                pixmap.draw_pixmap(
                    ix as i32,
                    iy as i32,
                    pm.as_ref(),
                    &paint,
                    Transform::identity(),
                    None,
                );
            }
            x += px + (GAP as f32 * f).round() as u32;
        }
        if !view.text.is_empty() {
            x = draw_text(ctx, pixmap, rect, &view, x);
        }
        if !ctx.horizontal {
            return;
        }
        let (graph, meter) = Self::charts(&view, ctx.thickness);
        let gap = (GAP as f32 * f).round() as u32;
        let left = rect.x + (PAD as f32 * f).round() as u32;
        let (accent, fg) = (ctx.theme.accent, ctx.theme.foreground);
        if graph > 0 {
            x += if x > left { gap } else { 0 };
            let (w, h) = (graph as f32 * f, ctx.thickness as f32 * f * 0.5);
            let y = rect.y as f32 + (rect.h as f32 - h) / 2.0;
            chart::graph(pixmap, (x as f32, y, w, h), &view.graph, accent, view.dim);
            x += w.round() as u32;
        }
        if let Some(value) = view.value.filter(|_| meter > 0) {
            x += if x > left { gap } else { 0 };
            let (w, h) = (meter as f32 * f, (5.0 * f).round());
            let y = rect.y as f32 + (rect.h as f32 - h) / 2.0;
            chart::meter(pixmap, (x as f32, y, w, h), value, fg, accent, view.dim);
        }
    }

    fn pointer(&mut self, _: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        match ev {
            PointerEvent::Enter | PointerEvent::Motion { .. } => self.hovered = true,
            PointerEvent::Leave => (self.hovered, self.pressed) = (false, false),
            // The right button opens the panel menu (edit, settings), as on empty places.
            PointerEvent::Press {
                button: Button::Right,
                ..
            } => {}
            PointerEvent::Press { button, .. } => {
                self.pressed = true;
                let name = if button == Button::Middle {
                    "middle"
                } else {
                    "left"
                };
                self.plugin.borrow().click(name);
            }
            PointerEvent::Release { .. } => self.pressed = false,
        }
        // A changed view comes from the plugin's thread later (the shell redraws then).
        Response {
            redraw: (hovered, pressed) != (self.hovered, self.pressed),
            request: None,
        }
    }
}

/// The view's text from `x`; returns where the next part starts.
fn draw_text(ctx: &mut Ctx, pixmap: &mut Pixmap, rect: Rect, view: &plugins::View, x: u32) -> u32 {
    let f = ctx.scale;
    let mut st = style(ctx.theme, f);
    if view.dim {
        st.color.a = (f32::from(st.color.a) * 0.5) as u8;
    }
    let (tw, th) = ctx.text.measure(&view.text, &st);
    // Vertical panels: centred and clipped to the widget.
    let tx = if ctx.horizontal {
        x as i32
    } else {
        rect.x as i32 + (rect.w as i32 - tw as i32) / 2
    };
    let ty = rect.y as i32 + (rect.h as i32 - th as i32) / 2;
    ctx.text.draw(pixmap, &view.text, &st, tx, ty, rect);
    x + tw
}

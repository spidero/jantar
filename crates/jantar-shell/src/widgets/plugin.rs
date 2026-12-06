//! A Lua plugin's widget: an icon and a text the plugin describes (see `plugins.rs`).
//! One plugin can be on several panels; each panel has its own widget. The plugin runs
//! in a thread of its own; the widget draws its last view and passes clicks on.

use std::cell::RefCell;
use std::rc::Rc;

use jantar_ui::{Button, Ctx, PointerEvent, Rect, Response, Size, Widget};
use jantar_xdg::icons::Icons;
use tiny_skia::{Pixmap, PixmapPaint, Transform};

use super::basic::{button_background, style};
use crate::plugins;

/// The icon theme, looked up only when a plugin shows an icon.
pub type IconTheme = Rc<RefCell<Option<Icons>>>;

pub struct PluginWidget {
    plugin: plugins::Shared,
    icons: IconTheme,
    hovered: bool,
    pressed: bool,
    /// The icon rendered: its name, size (physical px) and pixmap.
    icon: Option<(String, u32, Option<Pixmap>)>,
}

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

    fn icon(&mut self, name: &str, px: u32) -> Option<&Pixmap> {
        if self.icon.as_ref().is_none_or(|(n, s, _)| n != name || *s != px) {
            let mut theme = self.icons.borrow_mut();
            let icons = theme.get_or_insert_with(Icons::new);
            let pm = icons
                .lookup(name, px, 1)
                .and_then(|p| jantar_xdg::icons::render(&p, px));
            if pm.is_none() {
                log::debug!("plugin icon {name:?} not found");
            }
            self.icon = Some((name.to_owned(), px, pm));
        }
        self.icon.as_ref().and_then(|(_, _, p)| p.as_ref())
    }
}

impl Widget for PluginWidget {
    fn name(&self) -> &'static str {
        "plugin"
    }

    fn size(&mut self, ctx: &mut Ctx) -> Size {
        let plugin = self.plugin.borrow();
        let view = plugin.view();
        if view.hidden {
            return Size::Fixed(0);
        }
        if !ctx.horizontal {
            return Size::Fixed(ctx.thickness);
        }
        let icon = if view.icon.is_some() {
            Self::icon_size(ctx.thickness) + if view.text.is_empty() { 0 } else { GAP }
        } else {
            0
        };
        let (tw, _) = if view.text.is_empty() {
            (0, 0)
        } else {
            ctx.text.measure(&view.text, &style(ctx.theme, 1.0))
        };
        Size::Fixed(PAD + icon + tw + PAD)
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
        if let Some(name) = &view.icon {
            let px = (Self::icon_size(ctx.thickness) as f32 * f).round() as u32;
            let (ix, iy) = if ctx.horizontal {
                (x, rect.y + rect.h.saturating_sub(px) / 2)
            } else {
                (
                    rect.x + rect.w.saturating_sub(px) / 2,
                    rect.y + rect.h.saturating_sub(px) / 2,
                )
            };
            let opacity = if view.dim { 0.45 } else { 1.0 };
            if let Some(pm) = self.icon(name, px) {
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
        if view.text.is_empty() {
            return;
        }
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
    }

    fn pointer(&mut self, _: &mut Ctx, _: Rect, ev: PointerEvent) -> Response {
        let (hovered, pressed) = (self.hovered, self.pressed);
        match ev {
            PointerEvent::Scroll { .. } => {}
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

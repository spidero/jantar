//! The terminal's popup menu: the right-click menu (copy, paste, select all…) and the
//! question asked before pasting several lines. An xdg_popup on the window (or on the
//! quake terminal's layer surface) that draws a `jantar_ui::Menu`, like the shell's menus.
//!
//! The popup grabs the pointer and the keyboard: the compositor closes it (popup_done)
//! on a click elsewhere; arrows, Enter and Escape work in it.

use jantar_config::Theme;
use jantar_ui::{Item, Menu, Text};
use smithay_client_toolkit::{
    compositor::CompositorState,
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_seat::WlSeat, wl_shm, wl_surface::WlSurface},
        },
        protocols::{
            wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
            xdg::shell::client::xdg_positioner::{Anchor, ConstraintAdjustment, Gravity},
        },
    },
    shell::{
        wlr_layer::LayerSurface,
        xdg::{XdgPositioner, XdgShell, XdgSurface, popup::Popup, window::Window},
    },
    shm::{Shm, slot::SlotPool},
};
use tiny_skia::Pixmap;

use crate::app::{App, Ignore};

/// What a line of the menu does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Copy,
    Paste,
    PasteSelection,
    SelectAll,
    Clear,
    NewTab,
    NewWindow,
    Settings,
    /// Paste the text waiting for an answer.
    PasteConfirmed,
    Cancel,
}

/// The surface the popup belongs to.
pub enum Parent<'a> {
    Window(&'a Window),
    Layer(&'a LayerSurface),
}

pub struct TermMenu {
    popup: Popup,
    /// The window it was opened on.
    pub win: u64,
    menu: Menu,
    acts: Vec<Option<Act>>,
    /// Logical size: requested, then as configured.
    size: (u32, u32),
    scale120: u32,
    viewport: Option<WpViewport>,
    pool: Option<SlotPool>,
    configured: bool,
    /// A paste waiting for the answer: the tab and the text.
    pub pending: Option<(u64, String)>,
}

/// What opening a menu needs from the terminal.
pub struct Globals<'a> {
    pub compositor: &'a CompositorState,
    pub xdg: &'a XdgShell,
    pub viewporter: Option<&'a WpViewporter>,
    pub seat: &'a WlSeat,
    pub serial: u32,
}

impl TermMenu {
    /// Open `entries` with the top-left corner at `at` (logical px on the parent).
    /// None when the popup cannot be made.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        g: Globals,
        qh: &QueueHandle<App>,
        parent: Parent,
        win: u64,
        at: (i32, i32),
        scale120: u32,
        text: &mut Text,
        theme: &Theme,
        entries: Vec<(Item, Option<Act>)>,
    ) -> Option<Self> {
        let (items, acts): (Vec<Item>, Vec<Option<Act>>) = entries.into_iter().unzip();
        let menu = Menu::new(items);
        let size = menu.size(text, theme);

        let positioner = XdgPositioner::new(g.xdg)
            .map_err(|e| log::warn!("cannot create popup positioner: {e}"))
            .ok()?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(at.0, at.1, 1, 1);
        positioner.set_anchor(Anchor::TopLeft);
        positioner.set_gravity(Gravity::BottomRight);
        positioner.set_constraint_adjustment(
            ConstraintAdjustment::FlipX
                | ConstraintAdjustment::FlipY
                | ConstraintAdjustment::SlideX
                | ConstraintAdjustment::SlideY,
        );
        let surface = g.compositor.create_surface(qh);
        let viewport = g.viewporter.map(|v| v.get_viewport(&surface, qh, Ignore));
        let xdg_parent = match &parent {
            Parent::Window(w) => Some(w.xdg_surface()),
            Parent::Layer(_) => None,
        };
        let popup = Popup::from_surface(xdg_parent, &positioner, qh, surface, g.xdg)
            .map_err(|e| log::warn!("cannot create popup: {e}"))
            .ok()?;
        if let Parent::Layer(layer) = parent {
            layer.get_popup(popup.xdg_popup());
        }
        popup.xdg_popup().grab(g.seat, g.serial);
        popup.wl_surface().commit();
        Some(Self {
            popup,
            win,
            menu,
            acts,
            size,
            scale120: scale120.max(1),
            viewport,
            pool: None,
            configured: false,
            pending: None,
        })
    }

    pub fn is(&self, popup: &Popup) -> bool {
        &self.popup == popup
    }

    pub fn surface(&self) -> &WlSurface {
        self.popup.wl_surface()
    }

    pub fn configure(&mut self, shm: &Shm, text: &mut Text, theme: &Theme, size: (i32, i32)) {
        if size.0 > 0 && size.1 > 0 {
            self.size = (size.0 as u32, size.1 as u32);
        }
        self.configured = true;
        self.draw(shm, text, theme);
    }

    /// The action under (`x`, `y`) (logical, on the popup).
    pub fn act_at(&self, theme: &Theme, x: f64, y: f64) -> Option<Act> {
        let i = self.menu.item_at(theme, self.size.0, x, y)?;
        self.acts.get(i).copied().flatten()
    }

    /// Highlight the item under (`x`, `y`); redraws when it changed.
    pub fn hover(&mut self, shm: &Shm, text: &mut Text, theme: &Theme, at: Option<(f64, f64)>) {
        let index = at.and_then(|(x, y)| self.menu.item_at(theme, self.size.0, x, y));
        if self.menu.set_hovered(index) && self.configured {
            self.draw(shm, text, theme);
        }
    }

    /// Move the highlight by `step` enabled items (arrow keys), wrapping around.
    pub fn step(&mut self, shm: &Shm, text: &mut Text, theme: &Theme, step: i32) {
        let enabled: Vec<usize> = (0..self.acts.len())
            .filter(|&i| {
                self.acts[i].is_some() && matches!(self.menu.items()[i], Item::Action { enabled: true, .. })
            })
            .collect();
        if enabled.is_empty() {
            return;
        }
        let now = self
            .menu
            .hovered()
            .and_then(|h| enabled.iter().position(|&i| i == h));
        let n = enabled.len() as i32;
        let next = match now {
            Some(p) => (p as i32 + step).rem_euclid(n),
            None if step > 0 => 0,
            None => n - 1,
        };
        self.menu.set_hovered(Some(enabled[next as usize]));
        if self.configured {
            self.draw(shm, text, theme);
        }
    }

    /// The highlighted action (Enter).
    pub fn chosen(&self) -> Option<Act> {
        self.menu
            .hovered()
            .and_then(|i| self.acts.get(i).copied().flatten())
    }

    fn draw(&mut self, shm: &Shm, text: &mut Text, theme: &Theme) {
        let (lw, lh) = self.size;
        let factor = self.scale120 as f32 / 120.0;
        let scale = if self.viewport.is_some() {
            factor
        } else {
            (self.scale120 / 120).max(1) as f32
        };
        let dev = |v: u32| ((v as f32 * scale).round() as u32).max(1);
        let Some(mut pm) = Pixmap::new(dev(lw), dev(lh)) else {
            return;
        };
        let scale = pm.width() as f32 / lw.max(1) as f32;
        self.menu.draw(text, theme, &mut pm, scale);

        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let len = pm.data().len();
        if self.pool.as_ref().is_none_or(|p| p.len() < len * 2) {
            match SlotPool::new(len * 2, shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    log::error!("cannot create menu buffer pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else { return };
        let (buffer, canvas) = match pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) {
            Ok(b) => b,
            Err(e) => {
                log::error!("cannot create menu buffer {w}x{h}: {e}");
                return;
            }
        };
        let Some(canvas) = canvas.get_mut(..len) else {
            return;
        };
        // tiny-skia is premultiplied RGBA; Argb8888 little-endian is B, G, R, A.
        for (d, s) in canvas
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pm.data().as_chunks::<4>().0)
        {
            *d = [s[2], s[1], s[0], s[3]];
        }
        let surface = self.popup.wl_surface();
        match &self.viewport {
            Some(v) => v.set_destination(lw as i32, lh as i32),
            None => surface.set_buffer_scale((self.scale120 / 120).max(1) as i32),
        }
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_err() {
            return;
        }
        surface.commit();
    }
}

impl Drop for TermMenu {
    fn drop(&mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
    }
}

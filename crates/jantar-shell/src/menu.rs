//! Context menus: an xdg_popup on one of our layer surfaces that draws a `jantar_ui::Menu`.
//!
//! The popup grabs the pointer, so the compositor closes it (popup_done) on a click into
//! another client; clicks on our own surfaces are handled by the shell.

use jantar_config::Theme;
use jantar_ui::{Item, Menu, Text};
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_seat::WlSeat, wl_shm::Format, wl_surface::WlSurface},
        },
        protocols::{
            wp::{
                fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
                viewporter::client::wp_viewport::WpViewport,
            },
            xdg::shell::client::xdg_positioner::{Anchor, ConstraintAdjustment, Gravity},
        },
    },
    shell::{
        wlr_layer::LayerSurface,
        xdg::{XdgPositioner, popup::Popup},
    },
    shm::slot::SlotPool,
};
use tiny_skia::Pixmap;

use crate::render::{self, Target};
use crate::shell::{FractionalScale, Globals, Ignore, Shell};

/// What a menu item does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Start the settings program found when the menu opened.
    WallpaperSettings(std::path::PathBuf),
}

pub struct ContextMenu {
    popup: Popup,
    menu: Menu,
    /// Parallel to the menu items; None for separators and disabled items.
    actions: Vec<Option<Action>>,
    /// Registry id of the output whose surface is the parent.
    pub output: u32,
    /// Logical size: requested, then as configured.
    size: (u32, u32),
    scale120: u32,
    fractional: Option<(WpFractionalScaleV1, WpViewport)>,
    pool: Option<SlotPool>,
    format: Format,
    configured: bool,
}

/// Where to open a menu and on whose behalf.
pub struct Placement<'a> {
    pub parent: &'a LayerSurface,
    pub output: u32,
    /// Pointer position on the parent (logical px).
    pub at: (f64, f64),
    pub seat: &'a WlSeat,
    /// Serial of the button press that opens the menu (needed for the grab).
    pub serial: u32,
    pub scale120: u32,
}

impl ContextMenu {
    /// Create the popup; it is drawn on its first configure. None when the compositor has
    /// no xdg_wm_base or the popup cannot be created.
    pub fn open(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        place: Placement,
        entries: Vec<(Item, Option<Action>)>,
    ) -> Option<Self> {
        let xdg = globals.xdg_shell.as_ref()?;
        let (items, actions): (Vec<Item>, Vec<Option<Action>>) = entries.into_iter().unzip();
        let menu = Menu::new(items);
        let size = menu.size(text, theme);

        let positioner = XdgPositioner::new(xdg)
            .map_err(|e| log::warn!("cannot create popup positioner: {e}"))
            .ok()?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        // Top-left corner at the pointer; flipped or slid to stay on the output.
        positioner.set_anchor_rect(place.at.0 as i32, place.at.1 as i32, 1, 1);
        positioner.set_anchor(Anchor::TopLeft);
        positioner.set_gravity(Gravity::BottomRight);
        positioner.set_constraint_adjustment(
            ConstraintAdjustment::FlipX
                | ConstraintAdjustment::FlipY
                | ConstraintAdjustment::SlideX
                | ConstraintAdjustment::SlideY,
        );

        let surface = globals.compositor.create_surface(qh);
        let fractional = match (&globals.fractional_scale, &globals.viewporter) {
            (Some(manager), Some(viewporter)) => Some((
                manager.get_fractional_scale(&surface, qh, FractionalScale),
                viewporter.get_viewport(&surface, qh, Ignore),
            )),
            _ => None,
        };
        let popup = Popup::from_surface(None, &positioner, qh, surface, xdg)
            .map_err(|e| log::warn!("cannot create popup: {e}"))
            .ok()?;
        place.parent.get_popup(popup.xdg_popup());
        popup.xdg_popup().grab(place.seat, place.serial);
        popup.wl_surface().commit();
        Some(Self {
            popup,
            menu,
            actions,
            output: place.output,
            size,
            scale120: place.scale120.max(1),
            fractional,
            pool: None,
            format: render::pick_format(&globals.shm),
            configured: false,
        })
    }

    pub fn is(&self, popup: &Popup) -> bool {
        &self.popup == popup
    }

    pub fn surface(&self) -> &WlSurface {
        self.popup.wl_surface()
    }

    pub fn is_fractional(&self, obj: &WpFractionalScaleV1) -> bool {
        self.fractional.as_ref().is_some_and(|(f, _)| f == obj)
    }

    pub fn set_scale120(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, scale120: u32) {
        let scale120 = scale120.max(1);
        if scale120 != self.scale120 {
            self.scale120 = scale120;
            if self.configured {
                self.draw(globals, text, theme);
            }
        }
    }

    pub fn configure(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, size: (i32, i32)) {
        if size.0 > 0 && size.1 > 0 {
            self.size = (size.0 as u32, size.1 as u32);
        }
        self.configured = true;
        self.draw(globals, text, theme);
    }

    /// The pointer moved to `pos` on the menu (None = it left); redraws on a change.
    pub fn hover(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, pos: Option<(f64, f64)>) {
        let index = pos.and_then(|(x, y)| self.menu.item_at(theme, self.size.0, x, y));
        if self.menu.set_hovered(index) && self.configured {
            self.draw(globals, text, theme);
        }
    }

    /// The action of the enabled item at `pos`, if any.
    pub fn action_at(&self, theme: &Theme, pos: (f64, f64)) -> Option<Action> {
        let i = self.menu.item_at(theme, self.size.0, pos.0, pos.1)?;
        self.actions.get(i).cloned().flatten()
    }

    fn draw(&mut self, globals: &Globals, text: &mut Text, theme: &Theme) {
        let f = self.scale120 as f32 / 120.0;
        let (lw, lh) = self.size;
        // Integer buffer_scale without wp_fractional_scale.
        let device = |v: u32| match self.fractional {
            Some(_) => (v as f32 * f).round() as u32,
            None => v * (self.scale120 / 120).max(1),
        };
        let Some(mut pm) = Pixmap::new(device(lw), device(lh)) else {
            return;
        };
        let scale = pm.width() as f32 / lw.max(1) as f32;
        self.menu.draw(text, theme, &mut pm, scale);

        let len = pm.data().len();
        if self.pool.as_ref().is_none_or(|p| p.len() < len) {
            match SlotPool::new(len, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    log::error!("cannot create menu buffer pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else { return };
        let target = match &self.fractional {
            Some((_, viewport)) => Target::Viewport(viewport, (lw, lh)),
            None => Target::BufferScale((self.scale120 / 120).max(1) as i32),
        };
        render::present(pool, self.format, self.popup.wl_surface(), &pm, target, &[]);
    }
}

impl Drop for ContextMenu {
    fn drop(&mut self) {
        // sctk's Popup destroys the popup, xdg_surface and wl_surface; these are ours.
        if let Some((fractional, viewport)) = self.fractional.take() {
            fractional.destroy();
            viewport.destroy();
        }
    }
}

//! Small UI toolkit for the shell: text rendering, the `Widget` trait and layout.
//! Kept deliberately minimal; rich controls belong to jantar-settings (iced).

mod layout;
mod menu;
mod text;
mod widget;

pub use layout::{Size, layout};
pub use menu::{Item, Menu};
pub use text::{Style, Text, line_height};
pub use widget::{Button, Ctx, Magnify, PointerEvent, Rect, Request, Response, Side, Widget};

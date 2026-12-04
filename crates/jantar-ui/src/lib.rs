//! Small UI toolkit for the shell: text rendering, the `Widget` trait and layout.
//! Kept deliberately minimal; rich controls belong to jantar-settings (iced).

mod layout;
mod text;
mod widget;

pub use layout::{Size, layout};
pub use text::{Style, Text};
pub use widget::{Ctx, Rect, Widget};

//! freedesktop.org pieces shared by the shell (desktop icons, later the application
//! menu): icon theme lookup, MIME types from the shared MIME database, desktop entries
//! (`.desktop` files), installed applications, terminals, the trash and simple file operations; the plugin catalog.

pub mod apps;
pub mod autostart;
pub mod catalog;
pub mod defaults;
pub mod dirs;
pub mod entry;
pub mod files;
pub mod icons;
mod ini;
pub mod json;
pub mod mime;
#[cfg(feature = "portal")]
pub mod portal;
pub mod sha256;
pub mod terminal;
pub mod trash;

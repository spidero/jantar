//! freedesktop.org pieces shared by the shell (desktop icons, later the application
//! menu): icon theme lookup, MIME types from the shared MIME database, desktop entries
//! (`.desktop` files) and the trash.

pub mod apps;
pub mod dirs;
pub mod entry;
pub mod icons;
mod ini;
pub mod mime;
pub mod trash;

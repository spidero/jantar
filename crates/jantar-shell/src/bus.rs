//! Small helpers for the session bus connections (notifications, tray).

use zbus::Connection;
use zbus::fdo::{RequestNameFlags, RequestNameReply};

/// Take `name` unless another program owns it (never replacing it, never queueing):
/// Ok(true) when this connection owns it now, Ok(false) when another program does.
pub async fn own_name(conn: &Connection, name: &str) -> zbus::Result<bool> {
    match conn
        .request_name_with_flags(name, RequestNameFlags::DO_NOT_QUEUE)
        .await
    {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Ok(true),
        // zbus reports a name owned by another program as an error.
        Ok(_) | Err(zbus::Error::NameTaken) => Ok(false),
        Err(e) => Err(e),
    }
}

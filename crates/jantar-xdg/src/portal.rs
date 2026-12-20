//! "Choose…" dialogs through xdg-desktop-portal (org.freedesktop.portal.FileChooser), so the
//! dialog is the desktop's own and works the same in sandboxed setups.
//!
//! The call returns a Request object; the answer comes as its Response signal. The request
//! path is predictable from our unique bus name and a handle token, so we subscribe before
//! calling and cannot miss a fast answer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use futures_util::StreamExt;
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Proxy, Variant};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";

/// What to choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A file with one of these endings (any case); `name` names them in the dialog.
    Files {
        name: String,
        extensions: &'static [&'static str],
    },
    Directory,
}

/// Show the dialog; Ok(None) when the user cancelled it.
pub async fn choose(kind: Kind, title: String, folder: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    let err = |e: zbus::Error| e.to_string();
    let conn = Connection::session().await.map_err(err)?;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let token = format!(
        "jantar_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let sender = conn
        .unique_name()
        .ok_or("no unique D-Bus name")?
        .as_str()
        .trim_start_matches(':')
        .replace('.', "_");
    let request_path = format!("{DESKTOP_PATH}/request/{sender}/{token}");
    let request = Proxy::new(
        &conn,
        DESTINATION,
        request_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    .map_err(err)?;
    let mut responses = request.receive_signal("Response").await.map_err(err)?;

    let chooser = Proxy::new(
        &conn,
        DESTINATION,
        DESKTOP_PATH,
        "org.freedesktop.portal.FileChooser",
    )
    .await
    .map_err(err)?;
    let mut options: HashMap<&str, Variant> = HashMap::new();
    options.insert("handle_token", Variant::from(token.as_str()));
    options.insert("modal", Variant::from(true));
    match kind {
        Kind::Files { name, extensions } => {
            // a(sa(us)): one filter with glob patterns (0 = glob, 1 = MIME type).
            let patterns: Vec<(u32, String)> = extensions
                .iter()
                .flat_map(|e| [(0, format!("*.{e}")), (0, format!("*.{}", e.to_uppercase()))])
                .collect();
            options.insert("filters", Variant::from(vec![(name, patterns)]));
        }
        Kind::Directory => {
            options.insert("directory", Variant::from(true));
        }
    }
    if let Some(dir) = folder.filter(|d| d.is_dir()) {
        options.insert("current_folder", Variant::from(nul_terminated(&dir)));
    }
    let _handle: OwnedObjectPath = chooser
        .call("OpenFile", &("", title.as_str(), options))
        .await
        .map_err(|e| format!("FileChooser: {e}"))?;

    let message = responses.next().await.ok_or("the portal closed the request")?;
    let (code, mut results): (u32, HashMap<String, OwnedVariant>) =
        message.body().deserialize().map_err(err)?;
    // 0 = success, 1 = cancelled, 2 = other error.
    match code {
        0 => {}
        1 => return Ok(None),
        _ => return Err("the file dialog failed".into()),
    }
    let uris: Vec<String> = results
        .remove_entry("uris")
        .map(|(_, v)| Vec::<String>::try_from(v))
        .transpose()
        .map_err(err)?
        .unwrap_or_default();
    Ok(uris.first().and_then(|u| file_uri_to_path(u)))
}

/// The portal wants paths as NUL-terminated byte arrays (`ay`).
fn nul_terminated(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// `file:///home/a%20b/x.jpg` -> `/home/a b/x.jpg`; other schemes are not files.
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    // An optional host ("file://localhost/...") before the path.
    let path = &rest[rest.find('/')?..];
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris() {
        assert_eq!(
            file_uri_to_path("file:///home/a%20b/x.jpg"),
            Some(PathBuf::from("/home/a b/x.jpg"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/tmp/y.png"),
            Some(PathBuf::from("/tmp/y.png"))
        );
        assert_eq!(
            file_uri_to_path("file:///home/u/Obrazy/%C5%BC%C3%B3%C5%82w.jpg"),
            Some(PathBuf::from("/home/u/Obrazy/żółw.jpg"))
        );
        assert_eq!(file_uri_to_path("https://example.com/x.jpg"), None);
        assert_eq!(file_uri_to_path("file:///bad%2"), None);
    }

    #[test]
    fn nul_terminated_paths() {
        assert_eq!(nul_terminated(Path::new("/a")), b"/a\0".to_vec());
    }
}

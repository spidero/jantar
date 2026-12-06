//! The password check through PAM (service `jantar-lock`, /etc/pam.d/jantar-lock).
//!
//! It runs in a thread of its own: PAM may take seconds (a failed attempt waits on
//! purpose), the screen keeps drawing meanwhile.

use std::ffi::{OsStr, OsString};

use nonstick::{
    AuthnFlags, ConversationAdapter, ErrorCode, Result as PamResult, Transaction, TransactionBuilder,
};

const SERVICE: &str = "jantar-lock";

/// The PAM service: `jantar-lock`; debug builds take JANTAR_LOCK_PAM_SERVICE for tests
/// (a service that accepts any password). Release builds have no such switch.
fn service() -> String {
    #[cfg(debug_assertions)]
    if let Ok(s) = std::env::var("JANTAR_LOCK_PAM_SERVICE") {
        return s;
    }
    SERVICE.to_owned()
}

/// Answers PAM's questions: the user name to a plain prompt, the password to a hidden one.
struct Answers {
    user: String,
    password: String,
}

impl ConversationAdapter for Answers {
    fn prompt(&self, _: impl AsRef<OsStr>) -> PamResult<OsString> {
        Ok(OsString::from(&self.user))
    }

    fn masked_prompt(&self, _: impl AsRef<OsStr>) -> PamResult<OsString> {
        Ok(OsString::from(&self.password))
    }

    fn error_msg(&self, message: impl AsRef<OsStr>) {
        log::info!("PAM: {}", message.as_ref().to_string_lossy());
    }

    fn info_msg(&self, message: impl AsRef<OsStr>) {
        log::info!("PAM: {}", message.as_ref().to_string_lossy());
    }
}

impl Drop for Answers {
    fn drop(&mut self) {
        wipe(&mut self.password);
    }
}

/// Overwrite a password before its memory is freed.
pub fn wipe(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// True when `password` is the password of `user` (and the account may log in now).
pub fn check(user: &str, password: String) -> bool {
    let answers = Answers {
        user: user.to_owned(),
        password,
    };
    let result = TransactionBuilder::new_with_service(service())
        .username(user)
        .build(answers.into_conversation())
        .and_then(|mut txn| {
            txn.authenticate(AuthnFlags::empty())?;
            // An expired password still unlocks (changing it is the login's business,
            // not the locker's); a locked or expired account does not.
            match txn.account_management(AuthnFlags::empty()) {
                Err(ErrorCode::NewAuthTokRequired) => Ok(()),
                other => other,
            }
        });
    match result {
        Ok(()) => true,
        Err(e) => {
            log::info!("authentication failed: {e}");
            false
        }
    }
}

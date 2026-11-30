//! The board device token in the OS keyring (`board.token_store =
//! "keyring"`): the Secret Service on Linux, the login Keychain on macOS.
//!
//! The entry is the companion's own: service [`SERVICE`], account the board
//! name. Entries of other services (the board's native client, or any other
//! program) are never looked up, and when more than one item matches the
//! companion's own service and account, nothing is read and the owner is told
//! to remove the extras. A failing or missing keyring is an error, never a
//! reason to use the token file.
//!
//! `keyring_core::Error` is mapped to [`KeyringError`] here and never kept:
//! some of its variants carry the raw stored bytes, which must not reach
//! `Debug` output or a message.

use std::sync::Arc;

use keyring_core::{CredentialStore, Entry, Error};

use crate::board_token::{DeviceToken, TokenError, TokenStatus};

/// Keyring service name of every board token entry the companion owns.
pub const SERVICE: &str = "pohunek-companion";

/// Why the OS keyring entry of a board cannot be read, written, or removed.
/// Names the board, never carries the token.
#[derive(Debug, thiserror::Error)]
pub enum KeyringError {
    #[error("the OS keyring is not available: {reason}")]
    Unavailable { reason: String },
    #[error("the OS keyring refused access to the token of board {board}: {reason}")]
    NoAccess { board: String, reason: String },
    #[error(
        "the OS keyring has no device token for board {board} (service {SERVICE}); \
         store one with `pohunek-companion board token set`"
    )]
    NotStored { board: String },
    #[error(
        "the OS keyring holds {count} entries for service {SERVICE}, account {board}; \
         remove them with the keyring manager, then run `pohunek-companion board token set`"
    )]
    Ambiguous { board: String, count: usize },
    #[error("the OS keyring entry of board {board} does not hold a device token: {source}")]
    Invalid {
        board: String,
        #[source]
        source: TokenError,
    },
    #[error("the OS keyring entry of board {board} is not readable text")]
    Unreadable { board: String },
    #[error("the OS keyring failed for board {board}: {reason}")]
    Failed { board: String, reason: String },
}

/// Reads the board's token from its keyring entry.
pub fn read_token(board: &str) -> Result<DeviceToken, KeyringError> {
    match entry(board)?.get_password() {
        Ok(value) => DeviceToken::new(value).map_err(|source| KeyringError::Invalid {
            board: board.to_owned(),
            source,
        }),
        Err(Error::NoEntry) => Err(KeyringError::NotStored {
            board: board.to_owned(),
        }),
        Err(err) => Err(map_error(board, err)),
    }
}

/// `Stored` when the board's entry holds a usable token, `NotStored` when
/// there is no entry, and an error otherwise.
pub fn token_status(board: &str) -> Result<TokenStatus, KeyringError> {
    match read_token(board) {
        Ok(_) => Ok(TokenStatus::Stored),
        Err(KeyringError::NotStored { .. }) => Ok(TokenStatus::NotStored),
        Err(err) => Err(err),
    }
}

/// Creates or replaces the board's entry with `token`.
pub fn store_token(board: &str, token: &DeviceToken) -> Result<(), KeyringError> {
    entry(board)?
        .set_password(token.expose())
        .map_err(|err| map_error(board, err))
}

/// Removes the board's entry. `NotStored` when there was none.
pub fn clear_token(board: &str) -> Result<TokenStatus, KeyringError> {
    match entry(board)?.delete_credential() {
        Ok(()) => Ok(TokenStatus::Stored),
        Err(Error::NoEntry) => Ok(TokenStatus::NotStored),
        Err(err) => Err(map_error(board, err)),
    }
}

fn entry(board: &str) -> Result<Entry, KeyringError> {
    Entry::new_in_store(&platform_store()?, SERVICE, board).map_err(|err| map_error(board, err))
}

/// The platform store, built for each call: a CLI command makes one or two
/// keyring calls, so a long-lived D-Bus connection buys nothing.
#[cfg(target_os = "linux")]
fn platform_store() -> Result<Arc<CredentialStore>, KeyringError> {
    zbus_secret_service_keyring_store::Store::new()
        .map(|store| store as Arc<CredentialStore>)
        .map_err(unavailable)
}

#[cfg(target_os = "macos")]
fn platform_store() -> Result<Arc<CredentialStore>, KeyringError> {
    apple_native_keyring_store::keychain::Store::new()
        .map(|store| store as Arc<CredentialStore>)
        .map_err(unavailable)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn platform_store() -> Result<Arc<CredentialStore>, KeyringError> {
    Err(KeyringError::Unavailable {
        reason: "this platform has no supported OS keyring".to_owned(),
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn unavailable(err: Error) -> KeyringError {
    KeyringError::Unavailable {
        reason: safe_reason(&err),
    }
}

fn map_error(board: &str, err: Error) -> KeyringError {
    let board = board.to_owned();
    match err {
        Error::NoStorageAccess(_) => KeyringError::NoAccess {
            reason: safe_reason(&err),
            board,
        },
        Error::NoEntry => KeyringError::NotStored { board },
        Error::Ambiguous(entries) => KeyringError::Ambiguous {
            board,
            count: entries.len(),
        },
        Error::BadEncoding(_) | Error::BadDataFormat(..) => KeyringError::Unreadable { board },
        _ => KeyringError::Failed {
            reason: safe_reason(&err),
            board,
        },
    }
}

/// The error's text when its variant cannot hold stored bytes or entries;
/// a fixed description otherwise.
fn safe_reason(err: &Error) -> String {
    match err {
        Error::PlatformFailure(_)
        | Error::NoStorageAccess(_)
        | Error::NoEntry
        | Error::BadStoreFormat(_)
        | Error::TooLong(..)
        | Error::Invalid(..)
        | Error::NoDefaultStore
        | Error::NotSupportedByStore(_) => err.to_string(),
        Error::BadEncoding(_) | Error::BadDataFormat(..) => {
            "the stored value is not readable text".to_owned()
        }
        Error::Ambiguous(entries) => format!("{} matching entries", entries.len()),
        _ => "unrecognised keyring error".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MADE_UP: &[u8] = b"made-up-token-0123456789";

    #[test]
    fn errors_with_stored_bytes_never_show_them() {
        for err in [
            Error::BadEncoding(MADE_UP.to_vec()),
            Error::BadDataFormat(MADE_UP.to_vec(), Box::new(std::fmt::Error)),
        ] {
            assert!(!safe_reason(&err).contains("made-up"));
            let mapped = map_error("Work", err);
            let shown = format!("{mapped} {mapped:?}");
            assert!(!shown.contains("made-up"), "{shown}");
            assert!(matches!(mapped, KeyringError::Unreadable { .. }), "{shown}");
        }
    }
}

//! The board device token, its file store (`board.token_file`), and the
//! choice between that file and the OS keyring (`board.token_store`, see
//! `board_keyring`).
//!
//! The token is a secret: it never appears in `Debug` output, an error
//! message, or a log line. The file holds the token on one line, belongs to
//! the user, and is readable by nobody else (mode 0600 or stricter).

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;

use crate::board_keyring::{self, KeyringError};

/// Mode of a written token file: owner read and write only.
const TOKEN_FILE_MODE: u32 = 0o600;
/// Permission bits that would let a group or other users touch the file.
const FOREIGN_ACCESS_BITS: u32 = 0o077;

/// A board device token: one or more visible ASCII characters, so it can be
/// sent in an `Authorization` header without splitting it.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceToken(String);

/// Why a value is not a device token. Never carries the value or any part
/// of it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("the device token is empty")]
    Empty,
    #[error(
        "the device token holds a character that is not visible ASCII (a space, control \
         character, line break, or non-ASCII character) at position {position}"
    )]
    InvalidCharacter { position: usize },
    #[error("the device token is longer than {max} characters")]
    TooLong { max: usize },
}

impl DeviceToken {
    /// Longest accepted token, far above any real device token; it also
    /// bounds how much of the token file or stdin is read.
    pub const MAX_LEN: usize = 4096;

    /// How many bytes a reader of a token line takes: the longest token, its
    /// line feed, and one more byte so an overlong input is refused, not cut.
    pub const fn input_limit() -> u64 {
        // Lossless: MAX_LEN is a small constant.
        Self::MAX_LEN as u64 + 2
    }

    /// Accepts `value` when it is non-empty visible ASCII (`!` to `~`) of at
    /// most [`Self::MAX_LEN`] characters.
    pub fn new(value: String) -> Result<Self, TokenError> {
        if value.is_empty() {
            return Err(TokenError::Empty);
        }
        if value.len() > Self::MAX_LEN {
            return Err(TokenError::TooLong { max: Self::MAX_LEN });
        }
        if let Some(position) = value.chars().position(|c| !c.is_ascii_graphic()) {
            return Err(TokenError::InvalidCharacter {
                position: position + 1,
            });
        }
        Ok(Self(value))
    }

    /// Parses the text of a token file or of the `board token set` input:
    /// the token, optionally followed by one line feed, and nothing else.
    pub fn from_line(text: &str) -> Result<Self, TokenError> {
        Self::new(text.strip_suffix('\n').unwrap_or(text).to_owned())
    }

    /// The secret value, for building the `Authorization` header only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceToken(<redacted>)")
    }
}

/// Whether `board.token_file` holds a usable token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenStatus {
    Stored,
    NotStored,
}

/// Where the board's device token is kept: `board.token_file` or the OS
/// keyring entry of the board (`board.token_store = "keyring"`). A missing
/// or failing keyring is an error; the file is never used in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenLocation<'a> {
    File(&'a Path),
    Keyring { board: &'a str },
}

/// Why the configured token store cannot be read, written, or cleared.
#[derive(Debug, thiserror::Error)]
pub enum TokenStoreError {
    #[error(transparent)]
    File(#[from] TokenFileError),
    #[error(transparent)]
    Keyring(#[from] KeyringError),
}

impl TokenLocation<'_> {
    /// The stored token; an absent token is an error.
    pub fn read(self) -> Result<DeviceToken, TokenStoreError> {
        Ok(match self {
            Self::File(path) => read_token(path)?,
            Self::Keyring { board } => board_keyring::read_token(board)?,
        })
    }

    /// Whether a usable token is stored; a stored value that is not a token
    /// is an error.
    pub fn status(self) -> Result<TokenStatus, TokenStoreError> {
        Ok(match self {
            Self::File(path) => token_status(path)?,
            Self::Keyring { board } => board_keyring::token_status(board)?,
        })
    }

    /// Stores `token`, replacing any earlier one.
    pub fn store(self, token: &DeviceToken) -> Result<(), TokenStoreError> {
        match self {
            Self::File(path) => store_token(path, token)?,
            Self::Keyring { board } => board_keyring::store_token(board, token)?,
        }
        Ok(())
    }

    /// Removes the token. `NotStored` when there was none.
    pub fn clear(self) -> Result<TokenStatus, TokenStoreError> {
        Ok(match self {
            Self::File(path) => clear_token(path)?,
            Self::Keyring { board } => board_keyring::clear_token(board)?,
        })
    }
}

impl fmt::Display for TokenLocation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Keyring { board } => write!(
                f,
                "the OS keyring (service {}, account {board})",
                board_keyring::SERVICE
            ),
        }
    }
}

/// Why the token file cannot be used, read, written, or removed. Every
/// variant names the path; none carries the token.
#[derive(Debug, thiserror::Error)]
pub enum TokenFileError {
    #[error("{}: is a symbolic link; the token file must be a regular file", .path.display())]
    Symlink { path: PathBuf },
    #[error("{}: is not a regular file", .path.display())]
    NotRegular { path: PathBuf },
    #[error("{}: is owned by uid {owner}, not by the current user (uid {user})", .path.display())]
    ForeignOwner {
        path: PathBuf,
        owner: u32,
        user: u32,
    },
    #[error(
        "{}: has mode {mode:04o}; it must be 0600 or stricter (run `chmod 600` on it)",
        .path.display()
    )]
    OpenMode { path: PathBuf, mode: u32 },
    #[error("{}: does not hold a device token: {source}", .path.display())]
    Invalid {
        path: PathBuf,
        #[source]
        source: TokenError,
    },
    #[error("{}: the directory {} does not exist", .path.display(), .dir.display())]
    NoDirectory { path: PathBuf, dir: PathBuf },
    #[error("{}: cannot {action}: {source}", .path.display())]
    Io {
        path: PathBuf,
        action: &'static str,
        #[source]
        source: io::Error,
    },
}

fn io_error(path: &Path, action: &'static str, source: io::Error) -> TokenFileError {
    TokenFileError::Io {
        path: path.to_owned(),
        action,
        source,
    }
}

/// Reads the token from `path` after checking that it is a regular file of
/// the current user with mode 0600 or stricter. The checks run on the opened
/// descriptor, so the file cannot be swapped between check and read.
pub fn read_token(path: &Path) -> Result<DeviceToken, TokenFileError> {
    let file = open_checked(path)?;
    let mut text = String::new();
    file.take(DeviceToken::input_limit())
        .read_to_string(&mut text)
        .map_err(|source| io_error(path, "read", source))?;
    DeviceToken::from_line(&text).map_err(|source| TokenFileError::Invalid {
        path: path.to_owned(),
        source,
    })
}

/// `Stored` when `path` holds a usable token, `NotStored` when it does not
/// exist, and an error when it exists but is refused.
pub fn token_status(path: &Path) -> Result<TokenStatus, TokenFileError> {
    match read_token(path) {
        Ok(_) => Ok(TokenStatus::Stored),
        Err(TokenFileError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            Ok(TokenStatus::NotStored)
        }
        Err(err) => Err(err),
    }
}

/// Writes `token` to `path` with mode 0600: an exclusively created
/// temporary file in the same directory, synced, then renamed over `path`,
/// so a reader sees either the old file or the complete new one.
pub fn store_token(path: &Path, token: &DeviceToken) -> Result<(), TokenFileError> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or_else(|| TokenFileError::NoDirectory {
            path: path.to_owned(),
            dir: PathBuf::from("."),
        })?;
    if !dir.is_dir() {
        return Err(TokenFileError::NoDirectory {
            path: path.to_owned(),
            dir: dir.to_owned(),
        });
    }
    let temp = temp_path(path);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(TOKEN_FILE_MODE)
        .open(&temp)
        .map_err(|source| io_error(&temp, "create", source))?;
    // From here on the temporary file is ours and is removed on any failure.
    let written = write_synced(file, &temp, token).and_then(|()| {
        std::fs::rename(&temp, path).map_err(|source| io_error(path, "replace", source))
    });
    if written.is_err()
        && let Err(err) = std::fs::remove_file(&temp)
        && err.kind() != io::ErrorKind::NotFound
    {
        // The write error is the one reported; this one is only logged.
        tracing::error!(path = %temp.display(), error = %err, "remove the temporary token file");
    }
    written?;
    // The rename is durable only once the directory entry is synced.
    File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(|source| io_error(path, "sync the directory of", source))
}

/// Removes the token file. `NotStored` when there was none.
pub fn clear_token(path: &Path) -> Result<TokenStatus, TokenFileError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(TokenStatus::Stored),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(TokenStatus::NotStored),
        Err(source) => Err(io_error(path, "remove", source)),
    }
}

fn open_checked(path: &Path) -> Result<File, TokenFileError> {
    // O_NOFOLLOW refuses a symlink; O_NONBLOCK keeps a FIFO from blocking
    // the open before the file type is checked.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP) => {
            return Err(TokenFileError::Symlink {
                path: path.to_owned(),
            });
        }
        Err(errno) => return Err(io_error(path, "open", errno.into())),
    };
    let file = File::from(fd);
    let meta = file
        .metadata()
        .map_err(|source| io_error(path, "inspect", source))?;
    if !meta.file_type().is_file() {
        return Err(TokenFileError::NotRegular {
            path: path.to_owned(),
        });
    }
    let user = rustix::process::geteuid().as_raw();
    if meta.uid() != user {
        return Err(TokenFileError::ForeignOwner {
            path: path.to_owned(),
            owner: meta.uid(),
            user,
        });
    }
    let mode = meta.mode() & 0o7777;
    if mode & FOREIGN_ACCESS_BITS != 0 {
        return Err(TokenFileError::OpenMode {
            path: path.to_owned(),
            mode,
        });
    }
    Ok(file)
}

fn write_synced(mut file: File, temp: &Path, token: &DeviceToken) -> Result<(), TokenFileError> {
    file.write_all(token.expose().as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error(temp, "write", source))
}

/// A sibling of `path` that no other writer picks: hidden, with the process
/// id and the current time in nanoseconds.
fn temp_path(path: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    path.with_file_name(format!(".{name}.{}.{nanos}.tmp", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MADE_UP: &str = "made-up-token-0123456789";

    #[test]
    fn debug_output_never_contains_the_token() {
        let token = DeviceToken::new(MADE_UP.to_owned()).expect("valid made-up token");
        let debug = format!("{token:?} {:?} {:#?}", Some(&token), [&token]);
        assert!(!debug.contains(MADE_UP), "{debug}");
        assert!(!debug.contains("made-up"), "{debug}");
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn token_accepts_visible_ascii_only() {
        assert_eq!(
            DeviceToken::new(MADE_UP.to_owned()).map(|t| t.expose().to_owned()),
            Ok(MADE_UP.to_owned())
        );
        assert_eq!(DeviceToken::new(String::new()), Err(TokenError::Empty));
        assert!(DeviceToken::new("a".repeat(DeviceToken::MAX_LEN)).is_ok());
        assert_eq!(
            DeviceToken::new("a".repeat(DeviceToken::MAX_LEN + 1)),
            Err(TokenError::TooLong {
                max: DeviceToken::MAX_LEN
            })
        );
        for (bad, position) in [
            ("ab cd", 3),
            ("ab\rcd", 3),
            ("ab\ncd", 3),
            ("ab\tcd", 3),
            ("\u{7f}", 1),
            ("abč", 3),
            ("ab\u{202e}", 3),
        ] {
            assert_eq!(
                DeviceToken::new(bad.to_owned()),
                Err(TokenError::InvalidCharacter { position }),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_line_holds_the_token_and_at_most_one_line_feed() {
        let token = DeviceToken::from_line("abc\n").expect("one trailing line feed");
        assert_eq!(token.expose(), "abc");
        assert_eq!(
            DeviceToken::from_line("abc").map(|t| t.0),
            Ok("abc".to_owned())
        );
        assert_eq!(DeviceToken::from_line("\n"), Err(TokenError::Empty));
        for bad in ["abc\r\n", "abc\n\n", "abc\ndef", "abc\ndef\n", " abc\n"] {
            assert!(DeviceToken::from_line(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn errors_never_contain_the_token() {
        let value = format!("{MADE_UP} tail");
        let err = DeviceToken::new(value).expect_err("space is refused");
        assert!(!err.to_string().contains("made-up"), "{err}");
        assert!(!format!("{err:?}").contains("made-up"), "{err:?}");
    }
}

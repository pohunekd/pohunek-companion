//! `pohunek-companion board ...`: the manager board commands. The device token
//! is read from stdin only and never printed or logged.

use std::io::{self, BufRead, IsTerminal, Read};
use std::path::PathBuf;

use pohunek_companion_core::{
    BoardClient, BoardConfig, BoardError, Config, DeviceToken, NeedKind, NeedsList, TokenLocation,
    TokenStatus, inert_line,
};
use tracing::{error, info};

use crate::cli::{BoardCommand, TokenAction};

/// Why a board command failed. Never carries the token.
#[derive(Debug, thiserror::Error)]
enum BoardCommandError {
    #[error(transparent)]
    Config(#[from] pohunek_companion_core::ConfigError),
    #[error("{} has no [board] section", .0.display())]
    NoBoard(PathBuf),
    #[error("cannot read the token from stdin: {0}")]
    Stdin(io::Error),
    #[error("{0}; nothing was written")]
    Token(pohunek_companion_core::TokenError),
    #[error(transparent)]
    Store(#[from] pohunek_companion_core::TokenStoreError),
    #[error(transparent)]
    Board(#[from] BoardError),
}

/// Runs the command and exits the process: 0 on success (including "not
/// stored"), 1 on any error.
pub fn run(command: BoardCommand) -> ! {
    let action = match command {
        BoardCommand::Token { action } => action,
        BoardCommand::Needs { reads } => run_needs(reads),
    };
    let name = match action {
        TokenAction::Set => "set",
        TokenAction::Status => "status",
        TokenAction::Clear => "clear",
    };
    match run_token(action) {
        Ok(message) => {
            println!("{message}");
            std::process::exit(0);
        }
        Err(err) => {
            error!(command = name, error = %err, "board token");
            eprintln!("board token {name}: {err}");
            std::process::exit(1);
        }
    }
}

/// Reads the Needs you list `reads` times and exits: 0 when every read
/// succeeded, 1 at the first error.
fn run_needs(reads: u32) -> ! {
    match read_needs(reads) {
        Ok(()) => std::process::exit(0),
        Err(err) => {
            error!(command = "needs", error = %err, "board needs");
            eprintln!("board needs: {err}");
            std::process::exit(1);
        }
    }
}

fn read_needs(reads: u32) -> Result<(), BoardCommandError> {
    let board = board_config()?;
    let token = board.token_location().read()?;
    let mut client = BoardClient::new(&board, token);
    for read in 1..=reads {
        if read > 1 {
            std::thread::sleep(board.poll_interval());
        }
        let result = client.needs()?;
        if result.unchanged {
            println!(
                "board {}: unchanged ({} rows)",
                board.name,
                result.list.needs.len()
            );
        } else {
            print_needs(&result.list, board.text_max_chars);
        }
    }
    Ok(())
}

fn print_needs(list: &NeedsList, max_chars: usize) {
    for need in &list.needs {
        let verdict = if need.answerable() {
            "answerable"
        } else {
            "on board  "
        };
        let title = match (&need.title, &need.kind) {
            (Some(title), _) => inert_line(title, max_chars),
            (None, NeedKind::Other(kind)) => format!("({} item)", inert_line(kind, max_chars)),
            (None, _) => String::new(),
        };
        println!("{}  {verdict}  {title}", inert_line(&need.id, max_chars));
    }
    if list.omitted > 0 {
        println!("{} more rows past board.needs_max_items", list.omitted);
    }
    if list.dropped > 0 {
        println!("{} malformed rows dropped (see the log)", list.dropped);
    }
}

fn board_config() -> Result<BoardConfig, BoardCommandError> {
    let config = Config::load()?;
    config.board.ok_or_else(|| match Config::path() {
        Ok(path) => BoardCommandError::NoBoard(path),
        Err(err) => BoardCommandError::Config(err),
    })
}

fn run_token(action: TokenAction) -> Result<String, BoardCommandError> {
    let board = board_config()?;
    let location = board.token_location();
    match action {
        TokenAction::Set => {
            let token = read_stdin_token(&board.name)?;
            location.store(&token)?;
            info!(board = %board.name, store = %location, "board token stored");
            Ok(format!("board {}: token stored in {location}", board.name))
        }
        TokenAction::Status => {
            let status = location.status()?;
            info!(board = %board.name, store = %location, stored = status == TokenStatus::Stored, "board token status");
            Ok(match status {
                TokenStatus::Stored => format!("board {}: token stored in {location}", board.name),
                TokenStatus::NotStored => not_stored(&board.name, location),
            })
        }
        TokenAction::Clear => {
            let removed = location.clear()?;
            info!(board = %board.name, store = %location, removed = removed == TokenStatus::Stored, "board token cleared");
            Ok(match removed {
                TokenStatus::Stored => {
                    format!("board {}: token removed from {location}", board.name)
                }
                TokenStatus::NotStored => not_stored(&board.name, location),
            })
        }
    }
}

fn not_stored(board: &str, location: TokenLocation<'_>) -> String {
    match location {
        TokenLocation::File(path) => format!(
            "board {board}: token not stored ({} does not exist)",
            path.display()
        ),
        TokenLocation::Keyring { .. } => {
            format!("board {board}: token not stored (no entry in {location})")
        }
    }
}

/// One line from stdin: a terminal gives the line the owner typed or pasted,
/// with echo off; a pipe or file must hold exactly one line, so a value with
/// a line break is refused instead of cut. At most
/// [`DeviceToken::input_limit`] bytes are read either way.
fn read_stdin_token(board: &str) -> Result<DeviceToken, BoardCommandError> {
    let stdin = io::stdin().lock();
    let mut text = String::new();
    if stdin.is_terminal() {
        eprintln!("Paste the device token for board {board} and press Enter (input is hidden):");
        read_hidden_line(stdin, &mut text)?;
    } else {
        stdin
            .take(DeviceToken::input_limit())
            .read_to_string(&mut text)
            .map_err(BoardCommandError::Stdin)?;
    }
    DeviceToken::from_line(&text).map_err(BoardCommandError::Token)
}

/// Reads one line from the terminal with echo turned off, so the token never
/// shows on screen or in the scrollback; the original mode is restored even
/// when the read fails.
fn read_hidden_line(stdin: io::StdinLock<'_>, text: &mut String) -> Result<(), BoardCommandError> {
    use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
    let original = tcgetattr(&stdin).map_err(|errno| BoardCommandError::Stdin(errno.into()))?;
    let mut hidden = original.clone();
    hidden.local_modes.remove(LocalModes::ECHO);
    tcsetattr(&stdin, OptionalActions::Now, &hidden)
        .map_err(|errno| BoardCommandError::Stdin(errno.into()))?;
    let mut limited = stdin.take(DeviceToken::input_limit());
    let read = limited.read_line(text);
    let restored = tcsetattr(limited.get_ref(), OptionalActions::Now, &original);
    // The owner's Enter was not echoed; end the prompt line.
    eprintln!();
    read.map_err(BoardCommandError::Stdin)?;
    restored.map_err(|errno| BoardCommandError::Stdin(errno.into()))
}

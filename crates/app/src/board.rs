//! `pohunek-companion board ...`: the manager board commands. The device token
//! is read from stdin only and never printed or logged.

use std::io::{self, BufRead, IsTerminal, Read};
use std::path::PathBuf;

use pohunek_companion_core::{
    BoardConfig, Config, DeviceToken, TokenStatus, clear_token, store_token, token_status,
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
    File(#[from] pohunek_companion_core::TokenFileError),
}

/// Runs the command and exits the process: 0 on success (including "not
/// stored"), 1 on any error.
pub fn run(command: BoardCommand) -> ! {
    let BoardCommand::Token { action } = command;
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

fn board_config() -> Result<BoardConfig, BoardCommandError> {
    let config = Config::load()?;
    config.board.ok_or_else(|| match Config::path() {
        Ok(path) => BoardCommandError::NoBoard(path),
        Err(err) => BoardCommandError::Config(err),
    })
}

fn run_token(action: TokenAction) -> Result<String, BoardCommandError> {
    let board = board_config()?;
    let path = board.token_file.display();
    match action {
        TokenAction::Set => {
            let token = read_stdin_token(&board.name)?;
            store_token(&board.token_file, &token)?;
            info!(board = %board.name, path = %path, "board token stored");
            Ok(format!("board {}: token stored in {path}", board.name))
        }
        TokenAction::Status => {
            let status = token_status(&board.token_file)?;
            info!(board = %board.name, path = %path, stored = status == TokenStatus::Stored, "board token status");
            Ok(match status {
                TokenStatus::Stored => format!("board {}: token stored in {path}", board.name),
                TokenStatus::NotStored => format!(
                    "board {}: token not stored ({path} does not exist)",
                    board.name
                ),
            })
        }
        TokenAction::Clear => {
            let removed = clear_token(&board.token_file)?;
            info!(board = %board.name, path = %path, removed = removed == TokenStatus::Stored, "board token cleared");
            Ok(match removed {
                TokenStatus::Stored => format!("board {}: token removed from {path}", board.name),
                TokenStatus::NotStored => {
                    format!(
                        "board {}: token not stored ({path} does not exist)",
                        board.name
                    )
                }
            })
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

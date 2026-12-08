//! The sidebar's Board section: a worker thread reads the board's Needs you
//! list every `board.poll_interval_secs` and hands the rows and the
//! connection line to the window; a row opens its board page through
//! `open_command`. The UI thread never waits on the board.

use std::sync::{Arc, Mutex, PoisonError};

use pohunek_companion_core::{
    BoardClient, BoardConfig, BoardError, BoardProblem, BoardSectionView, OpenConfig, TokenStatus,
    board_status_line, is_question_id, open_board_page,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use tracing::{error, info, warn};

use crate::messages::{self, SharedStatusLines};
use crate::tray::{self, SharedTrayInput};
use crate::{AppWindow, BoardRowData, Tray, launch};

/// What the open and answer handlers need from the latest read: each row's
/// target by id, whether the companion can answer it, and whether the board
/// is connected.
#[derive(Default)]
struct OpenState {
    connected: bool,
    rows: Vec<(String, bool, Option<String>)>,
}

type SharedOpenState = Arc<Mutex<OpenState>>;

/// Shows the Board section when `board` is configured, starts its poller,
/// and wires the row actions. Without a `[board]` section nothing is shown,
/// no board request is made, and the tray stays as it is.
pub fn install(
    window: &AppWindow,
    board: Option<BoardConfig>,
    open: OpenConfig,
    tray: slint::Weak<Tray>,
    tray_input: SharedTrayInput,
    status: SharedStatusLines,
) {
    let Some(board) = board else {
        window.set_board_enabled(false);
        return;
    };
    window.set_board_enabled(true);
    window.set_board_name(board.name.as_str().into());
    let state = SharedOpenState::default();
    {
        let weak = window.as_weak();
        let state = state.clone();
        let name = board.name.clone();
        window.on_board_open(move |id| {
            let target = board_target(&state, &id);
            match target {
                Ok(target) => {
                    info!(board = %name, item = %id, "board item open requested from the row");
                    start_open(weak.clone(), open.clone(), target);
                }
                Err(reason) => {
                    warn!(board = %name, item = %id, reason, "board item open refused");
                }
            }
        });
    }
    {
        let state = state.clone();
        let name = board.name.clone();
        window.on_board_answer(move |id| {
            let id = id.to_string();
            match answer_row(&state, &id) {
                Ok(()) => {
                    info!(board = %name, item = %id, "board answer requested from the row");
                    if let Err(reason) = launch::spawn_answer(&id) {
                        warn!(board = %name, item = %id, reason, "cannot start the answer dialog");
                    }
                }
                Err(reason) => {
                    warn!(board = %name, item = %id, reason, "board answer refused");
                }
            }
        });
    }
    let weak = window.as_weak();
    let spawned = std::thread::Builder::new()
        .name("board-poll".to_owned())
        .spawn(move || Poller::new(board, status).run(&weak, &state, &tray, &tray_input));
    if let Err(err) = spawned {
        error!(error = %err, "start the board poller");
        window.set_board_status(format!("Board: cannot start the poller: {err}").into());
    }
}

fn board_target(state: &SharedOpenState, id: &str) -> Result<String, &'static str> {
    let state = state.lock().unwrap_or_else(PoisonError::into_inner);
    if !state.connected {
        return Err("the board is not connected");
    }
    state
        .rows
        .iter()
        .find(|(row, _, _)| row == id)
        .ok_or("the row is gone")?
        .2
        .clone()
        .ok_or("the row has no board page")
}

/// Accepts an answer request only for a row the latest read said is
/// answerable, and only for a checked question id: the dialog process gets
/// the id on its command line.
fn answer_row(state: &SharedOpenState, id: &str) -> Result<(), &'static str> {
    let state = state.lock().unwrap_or_else(PoisonError::into_inner);
    if !state.connected {
        return Err("the board is not connected");
    }
    let answerable = state
        .rows
        .iter()
        .find(|(row, _, _)| row == id)
        .map(|(_, answerable, _)| *answerable)
        .ok_or("the row is gone")?;
    if !answerable {
        return Err("the row is not answerable in the companion");
    }
    if !is_question_id(id) {
        return Err("the question id is malformed");
    }
    Ok(())
}

/// Runs the opener on a background thread (the launcher waits out its
/// observation window) and shows a failure in the window.
fn start_open(window: slint::Weak<AppWindow>, open: OpenConfig, target: String) {
    std::thread::spawn(move || {
        let outcome = open_board_page(&open, &target)
            .map_err(|err| format!("Cannot open the board item: {err}"));
        let applied = window.upgrade_in_event_loop(move |window| {
            if let Err(message) = outcome {
                window.set_open_error(message.into());
            }
        });
        if let Err(err) = applied {
            error!(error = %err, "deliver the board open outcome to the UI");
        }
    });
}

/// One board's reads. The client is built from the stored token on the first
/// read and again after the board refused the token, so a token set with
/// `board token set` is picked up without a restart.
struct Poller {
    config: BoardConfig,
    client: Option<BoardClient>,
    /// The board's status area, shared with the dismiss control.
    status: SharedStatusLines,
    /// The last result shown, so an unchanged read leaves the window alone.
    shown: Option<Result<BoardSectionView, BoardProblem>>,
}

impl Poller {
    fn new(config: BoardConfig, status: SharedStatusLines) -> Self {
        Self {
            config,
            client: None,
            status,
            shown: None,
        }
    }

    fn run(
        mut self,
        window: &slint::Weak<AppWindow>,
        state: &SharedOpenState,
        tray: &slint::Weak<Tray>,
        tray_input: &SharedTrayInput,
    ) {
        loop {
            let result = self.read();
            if self.shown.as_ref() != Some(&result) {
                self.log_change(&result);
                self.publish(window, state, tray, tray_input, &result);
                self.shown = Some(result);
            }
            std::thread::sleep(self.config.poll_interval());
        }
    }

    fn read(&mut self) -> Result<BoardSectionView, BoardProblem> {
        let mut client = match self.client.take() {
            Some(client) => client,
            None => self.connect()?,
        };
        let read = client.needs();
        // A refused token is read from the store again on the next poll.
        if !matches!(read, Err(BoardError::Unauthorized | BoardError::Forbidden)) {
            self.client = Some(client);
        }
        let read = read.map_err(BoardProblem::Request)?;
        Ok(BoardSectionView::new(
            &read.list,
            &self.config.url,
            self.config.text_max_chars,
        ))
    }

    fn connect(&self) -> Result<BoardClient, BoardProblem> {
        let location = self.config.token_location();
        let token = match location.status() {
            Ok(TokenStatus::Stored) => location.read(),
            Ok(TokenStatus::NotStored) => return Err(BoardProblem::NoToken),
            Err(err) => Err(err),
        }
        .map_err(|err| BoardProblem::TokenStore(err.to_string()))?;
        Ok(BoardClient::new(&self.config, token))
    }

    fn log_change(&self, result: &Result<BoardSectionView, BoardProblem>) {
        let board = &self.config.name;
        match result {
            Ok(view) => info!(
                board = %board,
                rows = view.rows.len(),
                more = view.more,
                "board section updated"
            ),
            Err(problem) => warn!(
                board = %board,
                status = %board_status_line(board, problem),
                "board not connected"
            ),
        }
    }

    /// Shows the rows of a successful read, or keeps the last rows dimmed
    /// with the reason in the status line.
    fn publish(
        &self,
        window: &slint::Weak<AppWindow>,
        state: &SharedOpenState,
        tray: &slint::Weak<Tray>,
        tray_input: &SharedTrayInput,
        result: &Result<BoardSectionView, BoardProblem>,
    ) {
        let board = match result {
            Ok(view) => tray::BoardTray {
                configured: true,
                connected: true,
                needs: view.rows.len() + view.more,
                rows: view.rows.clone(),
            },
            // A failed read counts nothing and lists nothing; the window keeps
            // the last rows dimmed for context.
            Err(_) => tray::BoardTray {
                configured: true,
                connected: false,
                ..Default::default()
            },
        };
        {
            let mut input = tray_input.lock().unwrap_or_else(PoisonError::into_inner);
            input.board = board;
        }
        let tray_weak = tray.clone();
        let tray_input = tray_input.clone();
        if let Err(err) = tray_weak.upgrade_in_event_loop(move |tray| {
            tray::apply_input(&tray, &tray_input);
        }) {
            error!(error = %err, "deliver the board needs to the tray");
        }
        let rows = match result {
            Ok(view) => Some((
                view.rows
                    .iter()
                    .map(|row| BoardRowData {
                        id: row.id.as_str().into(),
                        title: row.title.as_str().into(),
                        detail: row.detail.as_str().into(),
                        answerable: row.answerable,
                        can_open: row.target.is_some(),
                    })
                    .collect::<Vec<_>>(),
                i32::try_from(view.more).unwrap_or(i32::MAX),
            )),
            Err(_) => None,
        };
        let status = match result {
            Ok(_) => String::new(),
            Err(problem) => board_status_line(&self.config.name, problem),
        };
        {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.connected = result.is_ok();
            if let Ok(view) = result {
                state.rows = view
                    .rows
                    .iter()
                    .map(|row| (row.id.clone(), row.answerable, row.target.clone()))
                    .collect();
            }
        }
        let connected = result.is_ok();
        let status_lines = self.status.clone();
        let applied = window.upgrade_in_event_loop(move |window| {
            if let Some((rows, more)) = rows {
                window.set_board_rows(ModelRc::new(VecModel::from(rows)));
                window.set_board_more(more);
            }
            window.set_board_connected(connected);
            let shown = status_lines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .replace_single(messages::BOARD_KEY, (!status.is_empty()).then_some(status));
            window.set_board_status(shown.unwrap_or_default().into());
        });
        if let Err(err) = applied {
            error!(error = %err, "deliver the board section to the UI");
        }
    }
}

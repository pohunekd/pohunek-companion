//! The answer dialog for one answerable board question, in its own process
//! like the new-session and assistant dialogs. The question id is the only
//! command-line input; the dialog reads the configuration and the device
//! token itself, refetches the question for a fresh etag, and posts the
//! answer. Nothing is queued or retried: every failure is shown here.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use clap::Parser;
use pohunek_companion_core::{
    BoardClient, BoardConfig, BoardError, ChoiceOption, Config, DeviceToken, FieldInput, FormField,
    FormFieldKind, OpenConfig, QuestionForm, TokenStatus, ValuesError, build_values, inert_line,
    is_question_id, open_board_page, question_target,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use tracing::{error, info, warn};

use crate::{AnswerFieldData, AnswerWindow, TextClip};

const APP_ID: &str = "pohunek-companion-answer";

/// The window's phases, kept in sync with `answer.slint`.
const PHASE_LOADING: i32 = 0;
const PHASE_FORM: i32 = 1;
const PHASE_STALE: i32 = 2;
const PHASE_GONE: i32 = 3;
const PHASE_ERROR: i32 = 4;

/// The field kinds of `AnswerFieldData`.
const KIND_CHOICE: i32 = 0;
const KIND_BOOLEAN: i32 = 1;
const KIND_TEXT: i32 = 2;

/// Why the question cannot be answered from here. The message is shown in
/// the dialog and never carries the token.
#[derive(Debug, thiserror::Error)]
enum AnswerProblem {
    #[error(transparent)]
    Board(#[from] BoardError),
    #[error("{0}")]
    Token(String),
}

/// The question id is the only command-line input.
#[derive(Debug, Parser)]
pub struct Args {
    /// The id of the question to answer, `^q-[0-9a-f]+$`.
    #[arg(long)]
    pub question: String,
}

/// What the dialog knows while it runs. Without a `[board]` section there is
/// no board and no question; the dialog shows why.
struct Dialog {
    board: Option<BoardConfig>,
    open: Option<OpenConfig>,
    id: String,
    question: Option<QuestionForm>,
    inputs: Vec<FieldInput>,
}

type SharedDialog = Arc<Mutex<Dialog>>;

fn lock(dialog: &SharedDialog) -> MutexGuard<'_, Dialog> {
    // The state stays consistent across a panic elsewhere: every change is a
    // single store call.
    dialog.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs the dialog to answer one question.
pub fn run(args: Args) -> Result<(), slint::PlatformError> {
    let started = Instant::now();
    info!("answer dialog started");
    if !is_question_id(&args.question) {
        error!(question = %args.question, "malformed answer question id");
        eprintln!("answer: --question must match ^q-[0-9a-f]+$");
        std::process::exit(2);
    }
    let window = AnswerWindow::new()?;
    window
        .global::<TextClip>()
        .on_clip(|text, max_length| SharedString::from(clip_text(&text, max_length)));
    slint::set_xdg_app_id(APP_ID)?;
    let shared: SharedDialog = match Config::load() {
        Ok(config) => {
            let shared = Arc::new(Mutex::new(Dialog {
                board: config.board.clone(),
                open: Some(config.open()),
                id: args.question.clone(),
                question: None,
                inputs: Vec::new(),
            }));
            window.set_can_reload(config.board.is_some());
            if config.board.is_none() {
                error!("companion.toml has no [board] section");
                window.set_phase(PHASE_ERROR);
                window.set_error("companion.toml has no [board] section".into());
            }
            shared
        }
        Err(err) => {
            error!(error = %err, "load companion.toml");
            window.set_phase(PHASE_ERROR);
            window.set_error(err.to_string().into());
            Arc::new(Mutex::new(Dialog {
                board: None,
                open: None,
                id: args.question.clone(),
                question: None,
                inputs: Vec::new(),
            }))
        }
    };

    let weak = window.as_weak();
    let dialog = shared.clone();
    window.on_field_chosen(move |index, option| {
        let Some(window) = weak.upgrade() else { return };
        let Some(input) = chosen_input(&dialog, index, option) else {
            return;
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let mut dialog = lock(&dialog);
        if dialog.question.is_none() || index >= dialog.inputs.len() {
            return;
        }
        dialog.inputs[index] = input;
        let model = window.get_fields();
        if let Some(mut row) = model.row_data(index) {
            row.selected = option;
            model.set_row_data(index, row);
        }
        window.set_send_blocker(send_blocker(dialog.question.as_ref(), &dialog.inputs));
    });

    let weak = window.as_weak();
    let dialog = shared.clone();
    window.on_field_typed(move |index, text| {
        let Some(window) = weak.upgrade() else { return };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let mut dialog = lock(&dialog);
        if dialog.question.is_none() || index >= dialog.inputs.len() {
            warn!(field = index, "answer field out of range");
            return;
        }
        dialog.inputs[index] = FieldInput::Text(text.to_string());
        window.set_send_blocker(send_blocker(dialog.question.as_ref(), &dialog.inputs));
    });

    let weak = window.as_weak();
    let dialog = shared.clone();
    window.on_send(move || {
        let Some(window) = weak.upgrade() else { return };
        if window.get_busy() {
            return;
        }
        let (id, etag, values) = {
            let dialog = lock(&dialog);
            let Some(question) = dialog.question.clone() else {
                return;
            };
            let values = match build_values(&question.fields, &dialog.inputs) {
                Ok(values) => values,
                Err(ValuesError::Incomplete) => return,
                Err(err) => {
                    warn!(item = %question.id, error = %err, "answer values refused");
                    window.set_error(err.to_string().into());
                    return;
                }
            };
            (question.id, question.etag, values)
        };
        info!(item = %id, "board answer send requested from the dialog");
        window.set_busy(true);
        window.set_error("".into());
        let weak = window.as_weak();
        let dialog = dialog.clone();
        std::thread::spawn(move || {
            let outcome = send_answer(&dialog, &id, &etag, values);
            if let Err(err) = &outcome {
                warn!(item = %id, error = %err, "board answer failed");
            }
            let applied = weak.upgrade_in_event_loop(move |window| match outcome {
                Ok(()) => {
                    if let Err(err) = window.hide() {
                        error!(error = %err, "close the answer window");
                    }
                }
                Err(problem) => {
                    window.set_busy(false);
                    window.set_error(problem.to_string().into());
                    match problem {
                        AnswerProblem::Board(BoardError::Gone) => window.set_phase(PHASE_GONE),
                        AnswerProblem::Board(BoardError::Stale) => window.set_phase(PHASE_STALE),
                        // A refused token or an unreachable board keeps the
                        // form, with the reason.
                        _ => {}
                    }
                }
            });
            if let Err(err) = applied {
                error!(error = %err, "deliver the board answer outcome to the dialog");
            }
        });
    });

    let weak = window.as_weak();
    let dialog = shared.clone();
    window.on_reload(move || {
        let Some(window) = weak.upgrade() else { return };
        if lock(&dialog).board.is_none() {
            // The error state stays; there is no board to reload from.
            return;
        }
        window.set_busy(false);
        window.set_error("".into());
        window.set_phase(PHASE_LOADING);
        fetch_in_background(&dialog, window.as_weak(), started);
    });

    let weak = window.as_weak();
    let dialog = shared.clone();
    window.on_open_board(move || {
        let Some(window) = weak.upgrade() else { return };
        let (open, target) = {
            let dialog = lock(&dialog);
            let target = dialog.board.as_ref().and_then(|board| {
                dialog
                    .question
                    .as_ref()
                    .and_then(|question| question_target(&board.url, &question.id))
            });
            (dialog.open.clone(), target)
        };
        let (Some(open), Some(target)) = (open, target) else {
            window.set_error("Cannot open the board page: the board url is not openable".into());
            return;
        };
        let weak = window.as_weak();
        std::thread::spawn(move || {
            let outcome = open_board_page(&open, &target)
                .map_err(|err| format!("Cannot open the board page: {err}"));
            let applied = weak.upgrade_in_event_loop(move |window| {
                if let Err(message) = outcome {
                    window.set_error(message.into());
                }
            });
            if let Err(err) = applied {
                error!(error = %err, "deliver the board page outcome to the dialog");
            }
        });
    });

    let weak = window.as_weak();
    window.on_close_dialog(move || {
        let Some(window) = weak.upgrade() else { return };
        // A running send keeps the dialog: hiding it would end the process
        // before the POST is done and the outcome is shown.
        if window.get_busy() {
            info!("close ignored while an answer is running");
            return;
        }
        if let Err(err) = window.hide() {
            error!(error = %err, "hide the answer window");
        }
    });

    if lock(&shared).board.is_some() {
        fetch_in_background(&shared, window.as_weak(), started);
    }
    info!(
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "window shown"
    );
    window.run()
}

/// The input of a chosen chip, or why the choice cannot be an input.
fn chosen_input(shared: &SharedDialog, index: i32, option: i32) -> Option<FieldInput> {
    let index = usize::try_from(index).ok()?;
    let option = usize::try_from(option).ok()?;
    let dialog = lock(shared);
    let question = dialog.question.as_ref()?;
    let kind = &question.fields.get(index)?.kind;
    let input = match kind {
        FormFieldKind::Boolean if option <= 1 => FieldInput::Flag(option == 0),
        FormFieldKind::Choice { options, .. } if option < options.len() => {
            FieldInput::Index(option)
        }
        kind => {
            warn!(field = index, kind = ?kind, option, "answer option out of range");
            return None;
        }
    };
    Some(input)
}

/// Reads the question with a fresh etag on a background thread and shows the
/// form, or why it cannot be answered. The question travels as plain values;
/// the fields model is built in the event loop.
fn fetch_in_background(shared: &SharedDialog, window: slint::Weak<AnswerWindow>, started: Instant) {
    let id = lock(shared).id.clone();
    let shared = shared.clone();
    std::thread::spawn(move || {
        let outcome = read_question(&shared, &id);
        if let Err(err) = &outcome {
            warn!(item = %id, error = %err, "board question read failed");
        }
        let applied = window.upgrade_in_event_loop(move |window| match outcome {
            Ok(question) => {
                info!(
                    item = %id,
                    elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    "board question shown"
                );
                show_form(&window, &shared, question);
            }
            Err(problem) => {
                window.set_busy(false);
                window.set_error(problem.to_string().into());
                window.set_phase(match &problem {
                    AnswerProblem::Board(BoardError::Gone) => PHASE_GONE,
                    _ => PHASE_ERROR,
                });
            }
        });
        if let Err(err) = applied {
            error!(error = %err, "deliver the board question to the dialog");
        }
    });
}

/// Builds one question's board client from the stored token; the token is
/// never on a command line and never in a log line.
fn connect(board: &BoardConfig) -> Result<BoardClient, AnswerProblem> {
    let location = board.token_location();
    let token: DeviceToken = match location.status() {
        Ok(TokenStatus::Stored) => location.read(),
        Ok(TokenStatus::NotStored) => {
            return Err(AnswerProblem::Token(
                "no device token is stored for this board; set one with `pohunek-companion board token set`"
                    .to_owned(),
            ));
        }
        Err(err) => return Err(AnswerProblem::Token(err.to_string())),
    }
    .map_err(|err| AnswerProblem::Token(err.to_string()))?;
    Ok(BoardClient::new(board, token))
}

fn board_of(shared: &SharedDialog) -> Result<BoardConfig, AnswerProblem> {
    lock(shared)
        .board
        .clone()
        .ok_or_else(|| AnswerProblem::Token("companion.toml has no [board] section".to_owned()))
}

fn read_question(shared: &SharedDialog, id: &str) -> Result<QuestionForm, AnswerProblem> {
    let mut client = connect(&board_of(shared)?)?;
    client.question(id).map_err(AnswerProblem::Board)
}

fn send_answer(
    shared: &SharedDialog,
    id: &str,
    etag: &str,
    values: serde_json::Value,
) -> Result<(), AnswerProblem> {
    let mut client = connect(&board_of(shared)?)?;
    client
        .answer(id, etag, values)
        .map_err(AnswerProblem::Board)
}

/// Shows the question's form: sanitized text, one control per field, and the
/// recommended choice preselected.
fn show_form(window: &AnswerWindow, shared: &SharedDialog, question: QuestionForm) {
    let max_chars = lock(shared)
        .board
        .as_ref()
        .map_or(usize::MAX, |board| board.text_max_chars);
    let inputs = question
        .fields
        .iter()
        .map(|field| match &field.kind {
            FormFieldKind::Choice {
                recommended: Some(_),
                ..
            } => FieldInput::Index(0),
            _ => FieldInput::Unset,
        })
        .collect::<Vec<_>>();
    let rows = question
        .fields
        .iter()
        .map(|field| field_row(field, max_chars))
        .collect::<Vec<_>>();
    window.set_fields(ModelRc::new(VecModel::from(rows)));
    window.set_heading(inert_line(&question.title, max_chars).into());
    window.set_body(
        question
            .body
            .as_deref()
            .map(|body| SharedString::from(inert_line(body, max_chars)))
            .unwrap_or_default(),
    );
    window.set_manager_line(
        question
            .manager
            .as_deref()
            .map(|manager| {
                SharedString::from(format!("Asked by {}", inert_line(manager, max_chars)))
            })
            .unwrap_or_default(),
    );
    window.set_error("".into());
    let blocker = send_blocker(Some(&question), &inputs);
    {
        let mut dialog = lock(shared);
        dialog.question = Some(question);
        dialog.inputs = inputs;
    }
    window.set_send_blocker(blocker);
    window.set_phase(PHASE_FORM);
}

/// One field's control row; all board text goes through `inert_line`.
fn field_row(field: &FormField, max_chars: usize) -> AnswerFieldData {
    let label = inert_line(field.label.as_deref().unwrap_or(&field.name), max_chars);
    match &field.kind {
        FormFieldKind::Choice {
            options,
            recommended,
            why,
        } => {
            let mut notes = Vec::new();
            if recommended.is_some()
                && let Some(why) = why
            {
                notes.push(format!("Recommended: {}", inert_line(why, max_chars)));
            }
            for option in options {
                if let Some(note) = &option.note {
                    notes.push(format!(
                        "{}: {}",
                        inert_line(&option_label(option), max_chars),
                        inert_line(note, max_chars)
                    ));
                }
            }
            AnswerFieldData {
                label: label.into(),
                kind: KIND_CHOICE,
                chips: chips_model(
                    options
                        .iter()
                        .map(|option| {
                            SharedString::from(inert_line(&option_label(option), max_chars))
                        })
                        .collect(),
                ),
                selected: recommended.map_or(-1, |_| 0),
                notes: notes.join("\n").into(),
                max_length: 0,
            }
        }
        FormFieldKind::Boolean => AnswerFieldData {
            label: label.into(),
            kind: KIND_BOOLEAN,
            chips: chips_model(vec!["Yes".into(), "No".into()]),
            selected: -1,
            notes: "".into(),
            max_length: 0,
        },
        FormFieldKind::Text { max_length } => AnswerFieldData {
            label: label.into(),
            kind: KIND_TEXT,
            chips: ModelRc::default(),
            selected: -1,
            notes: "".into(),
            max_length: max_length
                .and_then(|length| i32::try_from(length).ok())
                .unwrap_or(0),
        },
    }
}

fn chips_model(labels: Vec<SharedString>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(labels))
}

/// What a chip shows: the option's label, or its value when it has none.
fn option_label(option: &ChoiceOption) -> String {
    if option.label.is_empty() {
        option.value.clone()
    } else {
        option.label.clone()
    }
}

/// Why Send stays disabled, empty when it is allowed.
fn send_blocker(question: Option<&QuestionForm>, inputs: &[FieldInput]) -> SharedString {
    match question {
        Some(question) => match build_values(&question.fields, inputs) {
            Ok(_) => SharedString::default(),
            Err(ValuesError::Incomplete) => "Fill every required field".into(),
            Err(err) => err.to_string().into(),
        },
        None => SharedString::default(),
    }
}

/// A one-line field's text: line breaks dropped, clipped to the field's
/// `maxLength` in characters.
fn clip_text(text: &str, max_length: i32) -> String {
    let clipped = text
        .chars()
        .filter(|character| !matches!(character, '\n' | '\r'));
    if max_length <= 0 {
        clipped.collect()
    } else {
        clipped.take(max_length as usize).collect()
    }
}

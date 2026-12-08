//! The window's status area: the visible lines of each area and what a
//! dismissal does to the owner's view.

use std::sync::{Arc, Mutex, PoisonError};

use pohunek_companion_core::StatusLines;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use tracing::{info, warn};

use crate::{AppWindow, SharedLayout, StatusLineData, lock};

/// The lines of one area, shared between the thread that sets them and the
/// UI thread that shows and dismisses them.
pub type SharedStatusLines = Arc<Mutex<StatusLines>>;

/// The board's line, keyed in its own area.
pub const BOARD_KEY: &str = "board";
/// The layout error line.
pub const LAYOUT_KEY: &str = "layout";

fn lock_lines(lines: &SharedStatusLines) -> std::sync::MutexGuard<'_, StatusLines> {
    lines.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shows the lines of `status` that the owner has not dismissed; UI thread
/// only. Rows are updated in place so a focused dismiss control survives an
/// update to another line.
pub fn show_status(window: &AppWindow, status: &SharedStatusLines) {
    let lines: Vec<StatusLineData> = lock_lines(status)
        .visible()
        .into_iter()
        .map(|line| StatusLineData {
            key: line.key.as_str().into(),
            signature: line.signature.as_str().into(),
            text: line.text.as_str().into(),
        })
        .collect();
    let model = window.get_status_lines();
    match model.as_any().downcast_ref::<VecModel<StatusLineData>>() {
        Some(rows) if rows.row_count() == lines.len() => {
            for (index, line) in lines.into_iter().enumerate() {
                match rows.row_data(index) {
                    Some(row)
                        if row.key == line.key
                            && row.signature == line.signature
                            && row.text == line.text => {}
                    _ => rows.set_row_data(index, line),
                }
            }
        }
        Some(rows) => rows.set_vec(lines),
        None => window.set_status_lines(ModelRc::new(VecModel::from(lines))),
    }
}

/// Wires the dismiss control of every message line. `hosts` holds the host
/// area, `board` the board's line, and `layout` the layout error line.
pub fn install(
    window: &AppWindow,
    hosts: SharedStatusLines,
    board: SharedStatusLines,
    layout: SharedLayout,
) {
    let weak = window.as_weak();
    window.on_dismiss_message(move |id, signature, _had_focus| {
        let Some(window) = weak.upgrade() else {
            return;
        };
        let id = id.to_string();
        let signature = signature.to_string();
        info!(line = %id, "message line dismissed");
        match id.as_str() {
            "error" => window.set_error("".into()),
            "log-error" => window.set_log_error("".into()),
            "attach-error" => window.set_attach_error("".into()),
            "attach-note" => window.set_attach_note("".into()),
            "launch-error" => window.set_launch_error("".into()),
            "group-error" => window.set_group_error("".into()),
            "open-error" => window.set_open_error("".into()),
            "rename-error" => window.set_rename_error("".into()),
            "board-status" => {
                lock_lines(&board).dismiss(BOARD_KEY, &signature);
                window.set_board_status("".into());
            }
            "layout-error" => {
                lock(&layout).layout_line.dismiss(LAYOUT_KEY, &signature);
                window.set_layout_error("".into());
            }
            other => match other.strip_prefix("status:") {
                Some(key) => {
                    lock_lines(&hosts).dismiss(key, &signature);
                    show_status(&window, &hosts);
                }
                None => warn!(line = %id, "unknown message line dismissed"),
            },
        }
    });
}

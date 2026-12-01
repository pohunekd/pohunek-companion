//! The sidebar's Board section as plain values: one display row per Needs you
//! item, the deep link a row opens, and the connection line for the window's
//! status area. Board text is untrusted: every shown string goes through
//! [`inert_line`], and a link is built only from `board.url` and a checked id.

use crate::board_client::BoardError;
use crate::board_needs::{BoardNeed, NeedKind, NeedsList, inert_line, is_question_id};
use crate::open::is_openable_url;

/// One Board row, ready to render as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRowView {
    /// The item id: whole when the row has a target (the id passed its
    /// pattern), else sanitized and clipped; safe to display and log.
    pub id: String,
    pub title: String,
    /// The manager of a question, or what kind of item the row is.
    pub detail: String,
    /// Whether the companion can answer the row itself (see
    /// [`BoardNeed::answerable`]).
    pub answerable: bool,
    /// The board page the row opens; `None` offers no open action.
    pub target: Option<String>,
}

/// The Board section: rows in the board's order and how many the board has
/// beyond `board.needs_max_items`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoardSectionView {
    pub rows: Vec<BoardRowView>,
    pub more: usize,
}

impl BoardSectionView {
    pub fn new(list: &NeedsList, board_url: &str, max_chars: usize) -> Self {
        Self {
            rows: list
                .needs
                .iter()
                .map(|need| row_view(need, board_url, max_chars))
                .collect(),
            more: list.omitted,
        }
    }
}

fn row_view(need: &BoardNeed, board_url: &str, max_chars: usize) -> BoardRowView {
    let title = match (&need.title, &need.kind) {
        (Some(title), _) => inert_line(title, max_chars),
        (None, NeedKind::Other(kind)) => format!("({} item)", inert_line(kind, max_chars)),
        (None, _) => String::new(),
    };
    let detail = match &need.kind {
        NeedKind::Question {
            manager: Some(manager),
            ..
        } => inert_line(manager, max_chars),
        NeedKind::Question { manager: None, .. } => "question".to_owned(),
        NeedKind::Request => "request".to_owned(),
        NeedKind::Other(kind) => inert_line(kind, max_chars),
    };
    let target = open_target(board_url, need);
    // An id that passed its pattern is kept whole, so the open action finds
    // its row even when `max_chars` is shorter than the id.
    let id = match target {
        Some(_) => need.id.clone(),
        None => inert_line(&need.id, max_chars),
    };
    BoardRowView {
        id,
        title,
        detail,
        answerable: need.answerable(),
        target,
    }
}

/// The board page of a question the answer dialog opens after the board
/// changed it. The id was checked when the dialog fetched its form.
pub fn question_target(board_url: &str, id: &str) -> Option<String> {
    let base = board_url.trim_end_matches('/');
    is_question_id(id)
        .then(|| format!("{base}/#question={id}"))
        .filter(|target| is_openable_url(target))
}

/// `^r-[0-9a-f]+$`: the only request ids the companion opens.
pub fn is_request_id(id: &str) -> bool {
    id.strip_prefix("r-").is_some_and(|hex| {
        !hex.is_empty() && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The board page of a row. A question opens `<url>/#question=<id>`. The
/// board's deep links have no fragment for a request, so a request opens the
/// board's start page, which lists it. An item type the companion does not
/// know, or an id that fails its pattern, opens nothing.
pub fn open_target(board_url: &str, need: &BoardNeed) -> Option<String> {
    let base = board_url.trim_end_matches('/');
    let target = match &need.kind {
        NeedKind::Question { .. } if is_question_id(&need.id) => {
            format!("{base}/#question={}", need.id)
        }
        NeedKind::Request if is_request_id(&need.id) => format!("{base}/"),
        _ => return None,
    };
    is_openable_url(&target).then_some(target)
}

/// Why the board's list is not current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardProblem {
    /// The configured store holds no device token.
    NoToken,
    /// The configured store could not be read; the message names the store
    /// and never carries the token.
    TokenStore(String),
    Request(BoardError),
}

/// The line the window's status area shows for a board that is not
/// connected.
pub fn board_status_line(board_name: &str, problem: &BoardProblem) -> String {
    match problem {
        BoardProblem::NoToken => {
            format!("Board {board_name}: no device token (run `pohunek-companion board token set`)")
        }
        BoardProblem::TokenStore(reason) => {
            format!("Board {board_name}: cannot read the device token: {reason}")
        }
        BoardProblem::Request(BoardError::Unauthorized) => {
            format!("Board {board_name}: token refused (401): it is wrong, expired or revoked")
        }
        BoardProblem::Request(BoardError::Forbidden) => {
            format!("Board {board_name}: the token lacks scope `answer` (403)")
        }
        BoardProblem::Request(err) => format!("Board {board_name}: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(id: &str, kind: NeedKind) -> BoardNeed {
        BoardNeed {
            id: id.to_owned(),
            order: 1,
            etag: "\"e\"".to_owned(),
            title: Some("T".to_owned()),
            kind,
        }
    }

    fn question() -> NeedKind {
        NeedKind::Question {
            body: None,
            manager: None,
            grant_scope: None,
            fields: Vec::new(),
        }
    }

    #[test]
    fn only_checked_ids_of_known_kinds_open_a_board_page() {
        let url = "http://127.0.0.1:8123/";
        assert_eq!(
            open_target(url, &need("q-1a08", question())).as_deref(),
            Some("http://127.0.0.1:8123/#question=q-1a08")
        );
        assert_eq!(
            open_target(
                "https://board.example/base",
                &need("r-2b01", NeedKind::Request)
            )
            .as_deref(),
            Some("https://board.example/base/")
        );
        for bad in ["q-", "q-1A", "q-1&x=y", "q-1 2", "r-2b01", "q-1\u{202e}"] {
            assert_eq!(open_target(url, &need(bad, question())), None, "{bad:?}");
        }
        for bad in ["r-", "r-X", "q-1a", "r-1/../x"] {
            assert_eq!(
                open_target(url, &need(bad, NeedKind::Request)),
                None,
                "{bad:?}"
            );
        }
        assert_eq!(
            question_target(url, "q-1a08").as_deref(),
            Some("http://127.0.0.1:8123/#question=q-1a08")
        );
        for bad in ["q-", "q-1A", "q-1&x=y", "q-1 2", "r-2b01"] {
            assert_eq!(question_target(url, bad), None, "{bad:?}");
        }
        assert_eq!(
            open_target(url, &need("p-1", NeedKind::Other("poll".to_owned()))),
            None
        );
    }
}

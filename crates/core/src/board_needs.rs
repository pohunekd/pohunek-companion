//! The board's Needs you list (owner API v2 `needs` collection) as plain
//! values, and whether the companion can answer a row itself. Only the fields
//! the companion reads are typed; unknown fields are ignored.

use std::fmt;

use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use crate::badge::{clip_display, sanitize};

/// The owner API version this client speaks.
pub const OWNER_API_VERSION: u32 = 2;
/// Longest hostile value (an id or a parse error) put in a log line.
const LOGGED_VALUE_MAX_CHARS: usize = 120;

/// An inclusive range of owner API versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct VersionRange {
    pub minimum: u32,
    pub maximum: u32,
}

impl VersionRange {
    /// The range this client supports.
    pub const SUPPORTED: Self = Self {
        minimum: OWNER_API_VERSION,
        maximum: OWNER_API_VERSION,
    };

    pub fn contains(self, version: u32) -> bool {
        self.minimum <= version && version <= self.maximum
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} to {}", self.minimum, self.maximum)
    }
}

/// One field of a question's answer form, as far as the answerable verdict
/// needs it. A flag the board left out is `None` and counts against
/// answering.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FieldKind {
    Text {
        multiline: Option<bool>,
    },
    Choice {
        multiple: Option<bool>,
    },
    Boolean,
    Number,
    /// A field type this client does not know.
    #[serde(other)]
    Unsupported,
}

impl FieldKind {
    /// A single choice, a boolean, or a one-line text.
    pub(crate) fn answerable(&self) -> bool {
        matches!(
            self,
            Self::Text {
                multiline: Some(false)
            } | Self::Choice {
                multiple: Some(false)
            } | Self::Boolean
        )
    }
}

/// What a Needs you row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeedKind {
    Question {
        body: Option<String>,
        manager: Option<String>,
        grant_scope: Option<String>,
        fields: Vec<FieldKind>,
    },
    Request,
    /// An item type this client does not know; it is opened on the board.
    Other(String),
}

/// One Needs you row. Text values are raw board data: show them only
/// through [`inert_line`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardNeed {
    /// The question id for a question (checked by [`is_question_id`]), the
    /// item id otherwise.
    pub id: String,
    pub order: i64,
    /// The item's etag, for answering it.
    pub etag: String,
    /// `None` for an item type this client does not know.
    pub title: Option<String>,
    pub kind: NeedKind,
}

impl BoardNeed {
    /// Whether the companion can answer this row itself: a question without
    /// a grant whose fields are all single choices, booleans or one-line
    /// texts. Every other row is opened on the board.
    pub fn answerable(&self) -> bool {
        match &self.kind {
            NeedKind::Question {
                grant_scope: None,
                fields,
                ..
            } => !fields.is_empty() && fields.iter().all(FieldKind::answerable),
            _ => false,
        }
    }
}

/// The rows of one read, in the board's `order`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NeedsList {
    pub needs: Vec<BoardNeed>,
    /// Rows past `board.needs_max_items`, not kept.
    pub omitted: usize,
    /// Rows that did not parse or carried a malformed question id; each is
    /// logged.
    pub dropped: usize,
}

/// Board text made safe for one line: control and invisible format characters removed,
/// whitespace collapsed, clipped to `max_chars`.
pub fn inert_line(text: &str, max_chars: usize) -> String {
    clip_display(&sanitize(text), max_chars)
}

/// `^q-[0-9a-f]+$`: the only question ids the companion uses.
pub fn is_question_id(id: &str) -> bool {
    id.strip_prefix("q-").is_some_and(|hex| {
        !hex.is_empty() && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

#[derive(Deserialize)]
struct WireVersions {
    owner: VersionRange,
}

/// The owner range of a `GET /api/versions` body.
pub fn parse_versions(value: Value) -> Result<VersionRange, String> {
    serde_json::from_value::<WireVersions>(value)
        .map(|versions| versions.owner)
        .map_err(|err| format!("/api/versions: {}", logged(&err.to_string())))
}

#[derive(Deserialize)]
struct WireCollection {
    items: Vec<Value>,
}

#[derive(Deserialize)]
struct WireHead {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    order: i64,
    etag: String,
}

#[derive(Deserialize)]
struct WireQuestionItem {
    question: WireQuestion,
    schema: WireSchema,
}

#[derive(Deserialize)]
struct WireQuestion {
    id: String,
    title: String,
    body: Option<String>,
    manager: Option<String>,
    grant_scope: Option<String>,
}

#[derive(Deserialize)]
struct WireSchema {
    fields: Vec<FieldKind>,
}

#[derive(Deserialize)]
struct WireRequestItem {
    request: WireRequest,
}

#[derive(Deserialize)]
struct WireRequest {
    title: String,
}

/// The rows of a `GET /api/v2/collections/needs` body, sorted by `order`
/// and cut to `max_items`. A row that does not parse is dropped; one log
/// line names the count and the first reason, so a hostile body cannot flood
/// the log. A body without an `items` list is an error.
pub fn parse_needs(value: Value, max_items: usize) -> Result<NeedsList, String> {
    let collection = serde_json::from_value::<WireCollection>(value)
        .map_err(|err| format!("the needs collection: {}", logged(&err.to_string())))?;
    let mut list = NeedsList::default();
    let mut first_reason = None;
    for item in collection.items {
        match parse_item(item) {
            Ok(need) => list.needs.push(need),
            Err(reason) => {
                first_reason.get_or_insert(reason);
                list.dropped += 1;
            }
        }
    }
    if let Some(reason) = first_reason {
        warn!(dropped = list.dropped, first_reason = %reason, "board needs rows dropped");
    }
    list.needs.sort_by_key(|need| need.order);
    list.omitted = list.needs.len().saturating_sub(max_items);
    list.needs.truncate(max_items);
    Ok(list)
}

fn parse_item(item: Value) -> Result<BoardNeed, String> {
    let head: WireHead = serde_json::from_value(item.clone()).map_err(row_error)?;
    let (id, title, kind) = match head.kind.as_str() {
        "question" => {
            let WireQuestionItem { question, schema } =
                serde_json::from_value(item).map_err(row_error)?;
            if !is_question_id(&question.id) {
                return Err(format!("malformed question id {}", logged(&question.id)));
            }
            let kind = NeedKind::Question {
                body: question.body,
                manager: question.manager,
                grant_scope: question.grant_scope,
                fields: schema.fields,
            };
            (question.id, Some(question.title), kind)
        }
        "request" => {
            let WireRequestItem { request } = serde_json::from_value(item).map_err(row_error)?;
            (head.id, Some(request.title), NeedKind::Request)
        }
        other => (head.id, None, NeedKind::Other(other.to_owned())),
    };
    Ok(BoardNeed {
        id,
        order: head.order,
        etag: head.etag,
        title,
        kind,
    })
}

fn row_error(err: serde_json::Error) -> String {
    logged(&err.to_string())
}

/// A board value or a parse error quoting one, made safe for a log line.
fn logged(text: &str) -> String {
    inert_line(text, LOGGED_VALUE_MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn question(id: &str, order: i64, grant: Option<&str>, fields: Value) -> Value {
        json!({
            "type": "question", "id": id, "order": order, "etag": "\"e\"", "extra": 1,
            "question": {"id": id, "title": "T", "body": "B", "manager": "m",
                         "grant_scope": grant, "status": "open"},
            "schema": {"fields": fields},
        })
    }

    fn verdicts(list: &NeedsList) -> Vec<(&str, bool)> {
        list.needs
            .iter()
            .map(|need| (need.id.as_str(), need.answerable()))
            .collect()
    }

    #[test]
    fn needs_parse_sorted_with_bad_rows_dropped() {
        let body = json!({"name": "needs", "rev": 3, "items": [
            {"type": "request", "id": "r-1", "order": 30, "etag": "\"r\"",
             "request": {"id": "r-1", "title": "Review", "to_manager": "x"}},
            question("q-0b", 20, None, json!([{"type": "slider", "name": "s"}])),
            question("Q-BAD", 5, None, json!([{"type": "boolean"}])),
            question("q-", 6, None, json!([{"type": "boolean"}])),
            {"type": "question", "id": "q-0c", "order": 7},
            {"type": "poll", "id": "p-1", "order": 10, "etag": "\"p\""},
            question("q-0a", 15, None, json!([{"type": "boolean"}])),
        ]});
        let list = parse_needs(body.clone(), 10).expect("a needs collection");
        assert_eq!(
            verdicts(&list),
            [
                ("p-1", false),
                ("q-0a", true),
                ("q-0b", false),
                ("r-1", false)
            ]
        );
        assert_eq!((list.dropped, list.omitted), (3, 0));
        assert_eq!(list.needs[0].kind, NeedKind::Other("poll".to_owned()));
        assert_eq!(list.needs[0].title, None);
        assert_eq!(list.needs[3].title.as_deref(), Some("Review"));
        match &list.needs[2].kind {
            NeedKind::Question { fields, .. } => assert_eq!(fields, &[FieldKind::Unsupported]),
            other => panic!("unexpected kind {other:?}"),
        }

        let cut = parse_needs(body, 2).expect("a needs collection");
        assert_eq!(verdicts(&cut), [("p-1", false), ("q-0a", true)]);
        assert_eq!(cut.omitted, 2);
        assert!(parse_needs(json!({"rev": 1}), 10).is_err());
    }

    #[test]
    fn only_simple_questions_without_a_grant_are_answerable() {
        let single = json!({"type": "choice", "multiple": false, "options": []});
        let line = json!({"type": "text", "multiline": false, "maxLength": 9});
        let cases = [
            (
                json!([single, {"type": "boolean"}, line.clone()]),
                None,
                true,
            ),
            (json!([{"type": "boolean"}]), Some("repo.push"), false),
            (json!([{"type": "choice", "multiple": true}]), None, false),
            (json!([{"type": "choice"}]), None, false),
            (json!([{"type": "text", "multiline": true}]), None, false),
            (json!([{"type": "text"}]), None, false),
            (json!([{"type": "number", "min": 0}]), None, false),
            (json!([line, {"type": "date"}]), None, false),
            (json!([]), None, false),
        ];
        for (fields, grant, answerable) in cases {
            let body = json!({"items": [question("q-1", 1, grant, fields.clone())]});
            let list = parse_needs(body, 10).expect("a needs collection");
            assert_eq!(verdicts(&list), [("q-1", answerable)], "{fields} {grant:?}");
        }
    }

    #[test]
    fn question_ids_are_lowercase_hex_after_the_prefix() {
        for good in ["q-0", "q-1a08", "q-deadbeef"] {
            assert!(is_question_id(good), "{good}");
        }
        for bad in ["q-", "q-1A", "q-1g", "r-1a", "q-1a/../x", " q-1", "q-1\n"] {
            assert!(!is_question_id(bad), "{bad:?}");
        }
    }
}

//! One answerable board question as the answer dialog shows it, and the
//! `values` object built from the dialog's input. Pure logic over plain
//! values: no HTTP, no Slint. Board text stays raw here; showing it goes
//! through [`inert_line`] at the UI edge.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::board_needs::{FieldKind, is_question_id};

/// One option of a single choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceOption {
    pub value: String,
    /// What the chip shows; empty labels fall back to the value.
    pub label: String,
    pub note: Option<String>,
}

/// One field of the question's answer form, only the answerable kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormField {
    pub name: String,
    pub label: Option<String>,
    /// A field the board requires; the dialog gates Send on it. A flag the
    /// board left out counts as required, so the companion never sends less
    /// than the board expects.
    pub required: bool,
    pub kind: FormFieldKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormFieldKind {
    /// One-line text, refused when longer than `max_length` characters.
    Text {
        max_length: Option<usize>,
    },
    Boolean,
    /// `recommended` is the index into `options` of the board's recommended
    /// choice, preselected and shown first; `why` says why it is
    /// recommended.
    Choice {
        options: Vec<ChoiceOption>,
        recommended: Option<usize>,
        why: Option<String>,
    },
}

/// A question the companion can answer, as the dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionForm {
    pub id: String,
    /// The item etag the answer POST sends as `If-Match`.
    pub etag: String,
    pub title: String,
    pub body: Option<String>,
    pub manager: Option<String>,
    pub fields: Vec<FormField>,
}

#[derive(Deserialize)]
struct WireHead {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    etag: String,
}

#[derive(Deserialize)]
struct WireQuestion {
    title: String,
    body: Option<String>,
    manager: Option<String>,
    grant_scope: Option<String>,
}

#[derive(Deserialize)]
struct WireSchema {
    fields: Vec<Value>,
}

#[derive(Deserialize)]
struct WireOption {
    value: String,
    label: Option<String>,
    note: Option<String>,
}

#[derive(Deserialize)]
struct WireField {
    name: String,
    label: Option<String>,
    required: Option<bool>,
    #[serde(rename = "maxLength")]
    max_length: Option<u64>,
    recommended: Option<String>,
    why: Option<String>,
    options: Option<Vec<WireOption>>,
}

/// The question of one needs item, or why the companion cannot answer it.
/// The error never quotes board text.
pub fn parse_question(item: &Value) -> Result<QuestionForm, String> {
    let head: WireHead = serde_json::from_value(item.clone())
        .map_err(|_| "the item is not a question".to_owned())?;
    if head.kind != "question" {
        return Err("the item is not a question".to_owned());
    }
    if !is_question_id(&head.id) {
        return Err("the question id is malformed".to_owned());
    }
    let wire: WireQuestionItem =
        serde_json::from_value(item.clone()).map_err(|_| "the question is malformed".to_owned())?;
    if wire.question.grant_scope.is_some() {
        return Err("grant questions are answered on the board".to_owned());
    }
    let mut fields = Vec::new();
    for (index, field) in wire.schema.fields.iter().enumerate() {
        let form = form_field(field).map_err(|reason| format!("field {index}: {reason}"))?;
        fields.push(form);
    }
    if fields.is_empty() {
        return Err("the question has no answerable field".to_owned());
    }
    Ok(QuestionForm {
        id: head.id,
        etag: head.etag,
        title: wire.question.title,
        body: wire.question.body,
        manager: wire.question.manager,
        fields,
    })
}

#[derive(Deserialize)]
struct WireQuestionItem {
    question: WireQuestion,
    schema: WireSchema,
}

/// One form field, or why the companion cannot answer this kind. The
/// answerable verdict comes from [`FieldKind`], so the dialog never shows a
/// kind the row verdict would have refused.
fn form_field(field: &Value) -> Result<FormField, String> {
    let kind: FieldKind =
        serde_json::from_value(field.clone()).map_err(|_| "the field is malformed".to_owned())?;
    if !kind.answerable() {
        return Err("the field is not answerable in the companion".to_owned());
    }
    let wire: WireField =
        serde_json::from_value(field.clone()).map_err(|_| "the field is malformed".to_owned())?;
    let form_kind = match kind {
        FieldKind::Boolean => FormFieldKind::Boolean,
        FieldKind::Text { .. } => FormFieldKind::Text {
            max_length: wire
                .max_length
                .and_then(|length| usize::try_from(length).ok()),
        },
        FieldKind::Choice { .. } => {
            let mut options = wire
                .options
                .unwrap_or_default()
                .into_iter()
                .map(|option| ChoiceOption {
                    value: option.value,
                    label: option.label.unwrap_or_default(),
                    note: option.note,
                })
                .collect::<Vec<_>>();
            if options.is_empty() {
                return Err("the choice has no options".to_owned());
            }
            // The recommended option leads the chips and is preselected, so
            // the dialog's chip index is the index into `options`. The other
            // options keep their order.
            let recommended = wire
                .recommended
                .and_then(|value| options.iter().position(|option| option.value == value))
                .map(|position| {
                    let recommended = options.remove(position);
                    options.insert(0, recommended);
                    0
                });
            FormFieldKind::Choice {
                options,
                recommended,
                why: wire.why,
            }
        }
        FieldKind::Unsupported => {
            return Err("the field is not answerable in the companion".to_owned());
        }
        FieldKind::Number => {
            return Err("the field is not answerable in the companion".to_owned());
        }
    };
    Ok(FormField {
        name: wire.name,
        label: wire.label,
        required: wire.required.unwrap_or(true),
        kind: form_kind,
    })
}

/// What the dialog holds for one field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldInput {
    Unset,
    Text(String),
    /// The chosen index into the field's options.
    Index(usize),
    Flag(bool),
}

/// Why `values` cannot be sent yet: a required field is unfilled, or an
/// input does not fit its field. The message never quotes board text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValuesError {
    #[error("a required field is still unfilled")]
    Incomplete,
    #[error("an answer does not fit its field: {0}")]
    Invalid(String),
}

/// The `values` object for one answer: one entry per filled field, in the
/// fields' order. An unfilled optional field is left out.
pub fn build_values(fields: &[FormField], inputs: &[FieldInput]) -> Result<Value, ValuesError> {
    if fields.len() != inputs.len() {
        return Err(ValuesError::Invalid(
            "the inputs do not match the fields".to_owned(),
        ));
    }
    let mut values = Map::new();
    for (field, input) in fields.iter().zip(inputs) {
        let value = field_value(field, input)?;
        if let Some(value) = value {
            values.insert(field.name.clone(), value);
        }
    }
    Ok(Value::Object(values))
}

/// One field's value, or `None` when an unfilled optional field is left out.
fn field_value(field: &FormField, input: &FieldInput) -> Result<Option<Value>, ValuesError> {
    match (&field.kind, input) {
        (FormFieldKind::Text { max_length }, FieldInput::Text(text)) => {
            if text.contains(['\n', '\r']) {
                return Err(ValuesError::Invalid(
                    "a one-line answer must not hold a line break".to_owned(),
                ));
            }
            if let Some(max_length) = max_length
                && text.chars().count() > *max_length
            {
                return Err(ValuesError::Invalid(
                    "a one-line answer is longer than its limit".to_owned(),
                ));
            }
            if text.trim().is_empty() {
                return field
                    .required
                    .then_some(())
                    .map_or(Ok(None), |_| Err(ValuesError::Incomplete));
            }
            Ok(Some(Value::String(text.clone())))
        }
        (FormFieldKind::Boolean, FieldInput::Flag(flag)) => Ok(Some(Value::Bool(*flag))),
        (FormFieldKind::Choice { options, .. }, FieldInput::Index(index)) => {
            match options.get(*index) {
                Some(option) => Ok(Some(Value::String(option.value.clone()))),
                None => Err(ValuesError::Invalid(
                    "the chosen option is not one of the field's options".to_owned(),
                )),
            }
        }
        // Unfilled optional fields are left out of `values`.
        (_, FieldInput::Unset) if !field.required => Ok(None),
        (_, FieldInput::Unset) => Err(ValuesError::Incomplete),
        // Text input in a chips field and the like cannot come from the
        // dialog's controls.
        (_, FieldInput::Text(_) | FieldInput::Index(_) | FieldInput::Flag(_)) => Err(
            ValuesError::Invalid("the answer does not fit the field's kind".to_owned()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn choice(options: &[(&str, &str)], recommended: Option<&str>, required: bool) -> FormField {
        FormField {
            name: "lane".to_owned(),
            label: Some("Lane".to_owned()),
            required,
            kind: FormFieldKind::Choice {
                options: options
                    .iter()
                    .map(|(value, label)| ChoiceOption {
                        value: (*value).to_owned(),
                        label: (*label).to_owned(),
                        note: None,
                    })
                    .collect(),
                recommended: recommended
                    .and_then(|value| options.iter().position(|(v, _)| *v == value)),
                why: None,
            },
        }
    }

    fn text(max_length: Option<usize>, required: bool) -> FormField {
        FormField {
            name: "name".to_owned(),
            label: None,
            required,
            kind: FormFieldKind::Text { max_length },
        }
    }

    fn boolean(required: bool) -> FormField {
        FormField {
            name: "confirm".to_owned(),
            label: None,
            required,
            kind: FormFieldKind::Boolean,
        }
    }

    fn values(fields: &[FormField], inputs: &[FieldInput]) -> Result<Value, ValuesError> {
        build_values(fields, inputs)
    }

    #[test]
    fn values_carry_the_option_value_the_flag_and_the_text() {
        let fields = [
            choice(&[("hold", "Hold"), ("full", "Full")], None, true),
            boolean(true),
            text(Some(40), true),
        ];
        let inputs = [
            FieldInput::Index(1),
            FieldInput::Flag(true),
            FieldInput::Text("Sample dashboard".to_owned()),
        ];
        assert_eq!(
            values(&fields, &inputs).expect("values"),
            json!({"lane": "full", "confirm": true, "name": "Sample dashboard"})
        );
        // A `No` flag is sent, not left out.
        let inputs = [
            FieldInput::Index(0),
            FieldInput::Flag(false),
            FieldInput::Text("x".into()),
        ];
        assert_eq!(
            values(&fields, &inputs).expect("values"),
            json!({"lane": "hold", "confirm": false, "name": "x"})
        );
    }

    #[test]
    fn unfilled_required_fields_gate_and_optional_ones_are_left_out() {
        let fields = [
            choice(&[("hold", "Hold"), ("full", "Full")], None, true),
            text(None, false),
        ];
        let unset = [FieldInput::Unset, FieldInput::Unset];
        assert_eq!(values(&fields, &unset), Err(ValuesError::Incomplete));
        // An optional empty answer is omitted, the required one still gates.
        let optional_text = [FieldInput::Unset, FieldInput::Text("".to_owned())];
        assert_eq!(
            values(&fields, &optional_text),
            Err(ValuesError::Incomplete)
        );
        let fields = [choice(&[("hold", "Hold")], None, false), text(None, false)];
        assert_eq!(values(&fields, &unset).expect("values"), json!({}));
        // An optional flag left out, an optional text filled.
        let inputs = [FieldInput::Unset, FieldInput::Text("v".into())];
        assert_eq!(
            values(&fields, &inputs).expect("values"),
            json!({"name": "v"})
        );
    }

    #[test]
    fn inputs_that_do_not_fit_are_refused() {
        let fields = [choice(&[("hold", "Hold"), ("full", "Full")], None, true)];
        let outside = [FieldInput::Index(2)];
        assert!(matches!(
            values(&fields, &outside),
            Err(ValuesError::Invalid(_))
        ));
        let long = text(Some(4), true);
        let over = [FieldInput::Text("toolong".to_owned())];
        assert!(matches!(
            values(&[long], &over),
            Err(ValuesError::Invalid(_))
        ));
        let line = text(None, true);
        let broken = [FieldInput::Text("two\nlines".to_owned())];
        assert!(matches!(
            values(&[line], &broken),
            Err(ValuesError::Invalid(_))
        ));
        // A text answer for a boolean field cannot come from the controls.
        let mixed = [FormField {
            name: "confirm".to_owned(),
            label: None,
            required: false,
            kind: FormFieldKind::Boolean,
        }];
        let inputs = [FieldInput::Text("yes".to_owned())];
        assert!(matches!(
            values(&mixed, &inputs),
            Err(ValuesError::Invalid(_))
        ));
    }

    #[test]
    fn the_dialog_refuses_what_the_row_verdict_refuses() {
        let grant = json!({
            "type": "question", "id": "q-1a07", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a07", "title": "T", "grant_scope": "repo.push"},
            "schema": {"fields": [{"type": "boolean", "name": "allow", "required": true}]},
        });
        assert_eq!(
            parse_question(&grant).err().as_deref(),
            Some("grant questions are answered on the board")
        );
        let multiline = json!({
            "type": "question", "id": "q-1a04", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a04", "title": "T"},
            "schema": {"fields": [
                {"type": "text", "name": "layout", "multiline": true, "required": true},
            ]},
        });
        assert!(parse_question(&multiline).is_err());
        let number = json!({
            "type": "question", "id": "q-1a05", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a05", "title": "T"},
            "schema": {"fields": [{"type": "number", "name": "retries", "min": 0, "max": 1}]},
        });
        assert!(parse_question(&number).is_err());
        let multiple = json!({
            "type": "question", "id": "q-1a06", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a06", "title": "T"},
            "schema": {"fields": [{"type": "choice", "name": "platforms", "multiple": true,
                                   "options": [{"value": "linux"}]}]},
        });
        assert!(parse_question(&multiple).is_err());
        let empty = json!({
            "type": "question", "id": "q-1a01", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a01", "title": "T"},
            "schema": {"fields": []},
        });
        assert_eq!(
            parse_question(&empty).err().as_deref(),
            Some("the question has no answerable field")
        );
        let request = json!({
            "type": "request", "id": "r-2b01", "order": 1, "etag": "\"e\"",
            "request": {"id": "r-2b01", "title": "Review"},
        });
        assert!(parse_question(&request).is_err());
    }

    #[test]
    fn a_question_parses_with_its_fields_and_recommended_option() {
        let question = json!({
            "type": "question", "id": "q-1a01", "order": 1, "etag": "\"e1\"",
            "question": {"id": "q-1a01", "title": "Pick a lane", "body": "Green.",
                         "manager": "mgr-alpha"},
            "schema": {"fields": [
                {"type": "choice", "name": "lane", "multiple": false,
                 "required": true, "recommended": "canary",
                 "why": "Canary limits the blast radius.",
                 "options": [{"value": "full", "label": "Full"},
                             {"value": "canary", "label": "Canary", "note": "Small first"},
                             {"value": "hold", "label": "Hold"}]},
            ]},
        });
        let form = parse_question(&question).expect("a question form");
        assert_eq!(form.id, "q-1a01");
        assert_eq!(form.etag, "\"e1\"");
        assert_eq!(form.fields.len(), 1);
        match &form.fields[0].kind {
            FormFieldKind::Choice {
                options,
                recommended,
                why: _,
            } => {
                assert_eq!(
                    options.iter().map(|o| o.value.as_str()).collect::<Vec<_>>(),
                    ["canary", "full", "hold"]
                );
                // The recommended option leads the chips and is preselected.
                assert_eq!(*recommended, Some(0));
                assert_eq!(options[0].value, "canary");
            }
            other => panic!("unexpected kind {other:?}"),
        }
        // A `required` flag the board left out counts as required.
        let lax = json!({
            "type": "question", "id": "q-1a03", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a03", "title": "Name"},
            "schema": {"fields": [
                {"type": "text", "name": "name", "multiline": false, "maxLength": 40},
            ]},
        });
        let form = parse_question(&lax).expect("a question form");
        assert!(form.fields[0].required);
        // An unknown recommended value preselects nothing.
        let odd = json!({
            "type": "question", "id": "q-1a02", "order": 1, "etag": "\"e\"",
            "question": {"id": "q-1a02", "title": "Confirm"},
            "schema": {"fields": [
                {"type": "choice", "name": "lane", "multiple": false,
                 "required": true, "recommended": "nope",
                 "options": [{"value": "hold", "label": "Hold"}]},
            ]},
        });
        let form = parse_question(&odd).expect("a question form");
        match &form.fields[0].kind {
            FormFieldKind::Choice { recommended, .. } => assert_eq!(*recommended, None),
            other => panic!("unexpected kind {other:?}"),
        }
    }
}

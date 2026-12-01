//! HTTP client for the board's owner API v2: the version gate and the Needs
//! you list with conditional GET. The device token goes only into the
//! `Authorization` header; no log line or error carries it.

use std::time::Instant;

use serde_json::Value;
use tracing::{debug, info};
use ureq::http::Response;
use ureq::http::header::{AUTHORIZATION, ETAG, IF_MATCH, IF_NONE_MATCH};

use crate::badge::sanitize;
use crate::board_answer::{QuestionForm, parse_question};
use crate::board_needs::{NeedsList, VersionRange, parse_needs, parse_versions};
use crate::{BoardConfig, DeviceToken};

const VERSIONS_PATH: &str = "/api/versions";
const NEEDS_PATH: &str = "/api/v2/collections/needs";
const ANSWER_PATH: &str = "/api/v2/questions";

/// Why a board request failed. Never carries the token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BoardError {
    #[error("the board is unreachable: {0}")]
    Unreachable(String),
    #[error("the board refused the device token (401): it is wrong, expired or revoked")]
    Unauthorized,
    #[error("the device token lacks the scope this request needs (403)")]
    Forbidden,
    #[error("the device token lacks the scope `answer` this request needs (403)")]
    ForbiddenAnswer,
    #[error(
        "the board speaks owner API versions {board}; the companion speaks versions {supported}"
    )]
    VersionMismatch {
        board: VersionRange,
        supported: VersionRange,
    },
    #[error(
        "the question changed on the board since it was read (412); answer it there or reload it here"
    )]
    Stale,
    #[error("the question is no longer open on the board (404)")]
    Gone,
    #[error("the board answered unexpectedly: {0}")]
    Protocol(String),
}

/// The Needs you list from one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsRead {
    pub list: NeedsList,
    /// The board answered 304: `list` is the one from the previous read.
    pub unchanged: bool,
}

/// One board's owner API. Remembers whether the version gate passed and the
/// last list with its `ETag`, for conditional reads.
pub struct BoardClient {
    agent: ureq::Agent,
    base: String,
    name: String,
    token: DeviceToken,
    max_items: usize,
    max_body: u64,
    version_checked: bool,
    last: Option<(String, NeedsList)>,
}

impl BoardClient {
    pub fn new(config: &BoardConfig, token: DeviceToken) -> Self {
        // The token must reach only `board.url`: a redirect is refused, not
        // followed, and the `*_PROXY` environment is ignored (a loopback
        // `http` board would hand the token to the proxy in cleartext).
        let agent = ureq::Agent::config_builder()
            .https_only(config.url.starts_with("https://"))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(config.request_timeout()))
            .build()
            .into();
        Self {
            agent,
            base: config.url.trim_end_matches('/').to_owned(),
            name: config.name.clone(),
            token,
            max_items: config.needs_max_items,
            max_body: config.response_max_bytes(),
            version_checked: false,
            last: None,
        }
    }

    /// Reads the Needs you list, checking the owner API version first after
    /// the start and after any failure. A 304 returns the previous list.
    pub fn needs(&mut self) -> Result<NeedsRead, BoardError> {
        let read = self.read_needs();
        if read.is_err() {
            self.version_checked = false;
        }
        read
    }

    /// Reads one answerable question with a fresh item etag, so the answer
    /// POST carries what the board holds now. A question the list does not
    /// hold any more is `Gone`.
    pub fn question(&mut self, id: &str) -> Result<QuestionForm, BoardError> {
        if !self.version_checked {
            self.check_version()?;
            self.version_checked = true;
        }
        let started = Instant::now();
        let mut response = self.get(NEEDS_PATH).call().map_err(transport_error)?;
        match response.status().as_u16() {
            200 => {}
            status => return Err(status_error(status, NEEDS_PATH)),
        }
        let body = self.read_json(&mut response, NEEDS_PATH)?;
        let item = body
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| BoardError::Protocol(format!("{NEEDS_PATH}: no items list")))?
            .iter()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(id));
        let form = match item {
            Some(item) => parse_question(item)
                .map_err(|reason| BoardError::Protocol(format!("{NEEDS_PATH}: {reason}")))?,
            None => return Err(BoardError::Gone),
        };
        debug!(
            board = %self.name,
            item = %id,
            fields = form.fields.len(),
            elapsed_ms = elapsed_ms(started),
            "board question read"
        );
        Ok(form)
    }

    /// Answers one question, identified by the item etag the last read
    /// carried. The id is a checked question id (`is_question_id`); the token
    /// goes only into the Authorization header. 412 and 404 name why the
    /// board refused; nothing is retried here.
    pub fn answer(&mut self, id: &str, etag: &str, values: Value) -> Result<(), BoardError> {
        if !crate::board_needs::is_question_id(id) {
            return Err(BoardError::Protocol(
                "the question id is malformed".to_owned(),
            ));
        }
        let started = Instant::now();
        let path = format!("{ANSWER_PATH}/{id}/answer");
        let body = match serde_json::to_vec(&serde_json::json!({ "values": values })) {
            // `values` is a parsed JSON object; serialization cannot fail.
            Ok(body) => body,
            Err(_) => {
                return Err(BoardError::Protocol(format!(
                    "{path}: the values are not JSON"
                )));
            }
        };
        let response = self
            .agent
            .post(format!("{}{path}", self.base))
            .header(AUTHORIZATION, format!("Bearer {}", self.token.expose()))
            .header(IF_MATCH, etag)
            .content_type("application/json")
            .send(body.as_slice())
            .map_err(transport_error)?;
        match response.status().as_u16() {
            200 => {
                info!(
                    board = %self.name,
                    item = %id,
                    elapsed_ms = elapsed_ms(started),
                    "board answer sent"
                );
                Ok(())
            }
            412 => Err(BoardError::Stale),
            404 => Err(BoardError::Gone),
            // The answer needs the scope `answer`, which the read did not.
            403 => Err(BoardError::ForbiddenAnswer),
            status => Err(status_error(status, &path)),
        }
    }

    fn read_needs(&mut self) -> Result<NeedsRead, BoardError> {
        if !self.version_checked {
            self.check_version()?;
            self.version_checked = true;
        }
        let started = Instant::now();
        let mut request = self.get(NEEDS_PATH);
        if let Some((etag, _)) = &self.last {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let mut response = request.call().map_err(transport_error)?;
        match response.status().as_u16() {
            304 => {
                let (_, list) = self.last.as_ref().ok_or_else(|| {
                    BoardError::Protocol(format!("{NEEDS_PATH}: 304 without an earlier list"))
                })?;
                debug!(board = %self.name, status = 304, elapsed_ms = elapsed_ms(started), "board needs unchanged");
                Ok(NeedsRead {
                    list: list.clone(),
                    unchanged: true,
                })
            }
            200 => {
                let etag = response
                    .headers()
                    .get(ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let list = parse_needs(self.read_json(&mut response, NEEDS_PATH)?, self.max_items)
                    .map_err(BoardError::Protocol)?;
                info!(
                    board = %self.name,
                    rows = list.needs.len(),
                    omitted = list.omitted,
                    dropped = list.dropped,
                    elapsed_ms = elapsed_ms(started),
                    "board needs read"
                );
                self.last = etag.map(|etag| (etag, list.clone()));
                Ok(NeedsRead {
                    list,
                    unchanged: false,
                })
            }
            status => Err(status_error(status, NEEDS_PATH)),
        }
    }

    fn check_version(&self) -> Result<(), BoardError> {
        let mut response = self.get(VERSIONS_PATH).call().map_err(transport_error)?;
        match response.status().as_u16() {
            200 => {}
            status => return Err(status_error(status, VERSIONS_PATH)),
        }
        let board = parse_versions(self.read_json(&mut response, VERSIONS_PATH)?)
            .map_err(BoardError::Protocol)?;
        if !board.contains(crate::board_needs::OWNER_API_VERSION) {
            return Err(BoardError::VersionMismatch {
                board,
                supported: VersionRange::SUPPORTED,
            });
        }
        debug!(board = %self.name, range = %board, "board owner API version accepted");
        Ok(())
    }

    fn get(&self, path: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent
            .get(format!("{}{path}", self.base))
            .header(AUTHORIZATION, format!("Bearer {}", self.token.expose()))
    }

    fn read_json(
        &self,
        response: &mut Response<ureq::Body>,
        path: &str,
    ) -> Result<Value, BoardError> {
        let bytes = response
            .body_mut()
            .with_config()
            .limit(self.max_body)
            .read_to_vec()
            .map_err(|err| match err {
                ureq::Error::BodyExceedsLimit(_) => BoardError::Protocol(format!(
                    "{path}: the response is larger than board.response_max_kib"
                )),
                other => transport_error(other),
            })?;
        serde_json::from_slice(&bytes)
            .map_err(|err| BoardError::Protocol(format!("{path}: not JSON: {err}")))
    }
}

fn transport_error(err: ureq::Error) -> BoardError {
    let reason = sanitize(&err.to_string());
    match err {
        ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::Tls(_)
        | ureq::Error::Rustls(_) => BoardError::Unreachable(reason),
        _ => BoardError::Protocol(reason),
    }
}

fn status_error(status: u16, path: &str) -> BoardError {
    match status {
        401 => BoardError::Unauthorized,
        403 => BoardError::Forbidden,
        300..=399 => BoardError::Protocol(format!("{path}: redirect refused (HTTP {status})")),
        _ => BoardError::Protocol(format!("{path}: HTTP {status}")),
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

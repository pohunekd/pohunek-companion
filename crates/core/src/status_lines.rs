//! Lines of the window's status area and which dismissed ones stay hidden.

use std::collections::HashMap;

use crate::live::{LiveHost, LiveUpdate};

/// One line of the status area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    /// Identity of the line's subject, for example `host:<target>`.
    pub key: String,
    /// What makes the failure distinct: its kind and reason, never a retry counter.
    pub signature: String,
    pub text: String,
}

/// The current lines of one status area and the dismissals that still hold.
#[derive(Debug, Default)]
pub struct StatusLines {
    lines: Vec<StatusLine>,
    /// Signature each dismissed key was dismissed at.
    dismissed: HashMap<String, String>,
}

impl StatusLines {
    /// Sets the current lines. A dismissal ends when its line is gone or its
    /// signature differs.
    pub fn replace(&mut self, lines: Vec<StatusLine>) {
        self.dismissed.retain(|key, signature| {
            lines
                .iter()
                .any(|line| &line.key == key && &line.signature == signature)
        });
        self.lines = lines;
    }

    /// One line whose signature is its text, or none; returns the text to show.
    pub fn replace_single(&mut self, key: &str, text: Option<String>) -> Option<String> {
        self.replace(
            text.into_iter()
                .map(|text| StatusLine {
                    key: key.to_owned(),
                    signature: text.clone(),
                    text,
                })
                .collect(),
        );
        self.visible().first().map(|line| line.text.clone())
    }

    /// Hides the current line `key` until its signature changes or it goes
    /// away. A `signature` that is not the current line's own leaves it
    /// visible, so a stale row cannot hide a failure the owner never saw.
    pub fn dismiss(&mut self, key: &str, signature: &str) {
        if let Some(line) = self
            .lines
            .iter()
            .find(|line| line.key == key && line.signature == signature)
        {
            self.dismissed
                .insert(line.key.clone(), line.signature.clone());
        }
    }

    /// Hides the current line `key` whatever its signature: for a single line
    /// whose text the window may join with other text it read elsewhere.
    pub fn dismiss_current(&mut self, key: &str) {
        if let Some(line) = self.lines.iter().find(|line| line.key == key) {
            self.dismissed
                .insert(line.key.clone(), line.signature.clone());
        }
    }

    pub fn visible(&self) -> Vec<&StatusLine> {
        self.lines
            .iter()
            .filter(|line| self.dismissed.get(&line.key) != Some(&line.signature))
            .collect()
    }
}

/// The status line of `host` after `update`; `None` when the update does not
/// leave the host down.
pub fn host_status_line(host: &LiveHost, update: &LiveUpdate) -> Option<StatusLine> {
    let (signature, line) = match update {
        LiveUpdate::Reconnecting {
            reason,
            code: Some(code),
            ..
        } => (
            format!("refused:{code}:{reason}"),
            format!("Connection refused ({code}): {reason}"),
        ),
        LiveUpdate::Reconnecting {
            attempt,
            reason,
            code: None,
        } => (
            format!("reconnecting:{reason}"),
            format!("Reconnecting (attempt {attempt}): {reason}"),
        ),
        LiveUpdate::Lost { reason } => (format!("lost:{reason}"), reason.clone()),
        LiveUpdate::Connected { .. } | LiveUpdate::Sessions(_) => return None,
    };
    let text = match &host.label {
        Some(label) => format!("{label}: {line}"),
        None => line,
    };
    Some(StatusLine {
        key: format!("host:{}", host.target),
        signature,
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::LiveHost;

    fn host(target: &str, label: &str) -> LiveHost {
        LiveHost {
            target: target.to_owned(),
            label: Some(label.to_owned()),
        }
    }

    fn reconnecting(attempt: u32, reason: &str) -> LiveUpdate {
        LiveUpdate::Reconnecting {
            attempt,
            reason: reason.to_owned(),
            code: None,
        }
    }

    #[test]
    fn a_dismissed_host_line_stays_hidden_while_the_same_failure_repeats() {
        let alpha = host("alpha", "alpha");
        let beta = host("beta", "beta");
        let mut lines = StatusLines::default();

        let first = host_status_line(&alpha, &reconnecting(1, "daemon request failed"))
            .expect("a reconnecting host is down");
        lines.replace(vec![
            first,
            host_status_line(&beta, &reconnecting(1, "daemon request failed"))
                .expect("a reconnecting host is down"),
        ]);
        lines.dismiss("host:alpha", "reconnecting:daemon request failed");

        lines.replace(vec![
            host_status_line(&alpha, &reconnecting(2, "daemon request failed"))
                .expect("a reconnecting host is down"),
            host_status_line(&beta, &reconnecting(2, "daemon request failed"))
                .expect("a reconnecting host is down"),
        ]);
        assert_eq!(
            lines
                .visible()
                .iter()
                .map(|line| line.key.as_str())
                .collect::<Vec<_>>(),
            vec!["host:beta"],
            "another host's line does not revive the dismissed one"
        );

        lines.replace(vec![
            host_status_line(&alpha, &reconnecting(3, "daemon request failed"))
                .expect("a reconnecting host is down"),
            host_status_line(&beta, &reconnecting(3, "daemon request failed"))
                .expect("a reconnecting host is down"),
        ]);
        assert_eq!(
            lines
                .visible()
                .iter()
                .map(|line| line.key.as_str())
                .collect::<Vec<_>>(),
            vec!["host:beta"],
            "a growing attempt count is not a new failure"
        );
    }

    #[test]
    fn a_dismissed_host_line_returns_with_a_different_failure() {
        let alpha = host("alpha", "alpha");
        let mut lines = StatusLines::default();

        let line = host_status_line(&alpha, &reconnecting(1, "daemon request failed"))
            .expect("a reconnecting host is down");
        lines.replace(vec![line]);
        lines.dismiss("host:alpha", "reconnecting:daemon request failed");
        assert!(lines.visible().is_empty());

        let line = host_status_line(&alpha, &reconnecting(2, "another reason"))
            .expect("a reconnecting host is down");
        lines.replace(vec![line]);
        assert_eq!(
            lines.visible().len(),
            1,
            "a different reason is a new failure"
        );

        lines.dismiss("host:alpha", "reconnecting:another reason");
        let line = host_status_line(
            &alpha,
            &LiveUpdate::Reconnecting {
                attempt: 3,
                reason: "daemon request failed".to_owned(),
                code: Some("version_mismatch".to_owned()),
            },
        )
        .expect("a refused host is down");
        lines.replace(vec![line]);
        assert_eq!(lines.visible().len(), 1, "a refusal is a new failure");
    }

    #[test]
    fn a_dismissed_host_line_returns_after_a_reconnect() {
        let alpha = host("alpha", "alpha");
        let mut lines = StatusLines::default();

        let line = host_status_line(&alpha, &reconnecting(1, "daemon request failed"))
            .expect("a reconnecting host is down");
        lines.replace(vec![line]);
        lines.dismiss("host:alpha", "reconnecting:daemon request failed");
        assert!(lines.visible().is_empty());

        lines.replace(vec![]);
        let line = host_status_line(&alpha, &reconnecting(1, "daemon request failed"))
            .expect("a reconnecting host is down");
        lines.replace(vec![line]);
        assert_eq!(lines.visible().len(), 1, "a reconnect ends the dismissal");

        let mut single = StatusLines::default();
        assert_eq!(
            single.replace_single("board", Some("board is down".to_owned())),
            Some("board is down".to_owned())
        );
        single.dismiss("board", "board is down");
        assert_eq!(
            single.replace_single("board", Some("board is down".to_owned())),
            None
        );
        assert_eq!(single.replace_single("board", None), None);
        assert_eq!(
            single.replace_single("board", Some("board is down".to_owned())),
            Some("board is down".to_owned()),
            "the same text is shown again after it went away"
        );
    }

    #[test]
    fn a_single_line_dismissed_currently_stays_hidden_whatever_its_signature() {
        let mut single = StatusLines::default();
        assert_eq!(
            single.replace_single("layout", Some("a".to_owned())),
            Some("a".to_owned())
        );

        single.dismiss_current("layout");
        assert_eq!(
            single.replace_single("layout", Some("a".to_owned())),
            None,
            "a dismissal of the current line does not need the line's signature"
        );
    }

    #[test]
    fn a_dismiss_with_a_stale_signature_hides_nothing() {
        let alpha = host("alpha", "alpha");
        let mut lines = StatusLines::default();

        let line = host_status_line(&alpha, &reconnecting(1, "daemon request failed"))
            .expect("a reconnecting host is down");
        lines.replace(vec![line]);
        lines.dismiss("host:alpha", "reconnecting:another reason");
        assert_eq!(
            lines.visible().len(),
            1,
            "a signature that is not the current line's hides nothing"
        );

        lines.dismiss("host:alpha", "reconnecting:daemon request failed");
        assert!(lines.visible().is_empty());
    }
}

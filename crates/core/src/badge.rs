use std::collections::BTreeMap;

use icu_properties::CodePointMapData;
use icu_properties::CodePointSetData;
use icu_properties::props::DefaultIgnorableCodePoint;
use icu_properties::props::Emoji;
use icu_properties::props::GeneralCategory;

const WORK_PREFIX: &str = "work.link.";
const LEGACY_PREFIX: &str = "link.";
const ROLE_KEY: &str = "work.role";

/// Marker appended to a clipped value.
const ELLIPSIS: char = '…';

/// U+2800 BRAILLE PATTERN BLANK.
const BRAILLE_PATTERN_BLANK: char = '\u{2800}';

/// The presentation selectors, kept when they follow an emoji.
const TEXT_PRESENTATION_SELECTOR: char = '\u{FE0E}';
const EMOJI_PRESENTATION_SELECTOR: char = '\u{FE0F}';

/// The Pohunek Work link fields of a session as sanitized plain text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkFacts {
    pub provider: Option<String>,
    pub kind: Option<String>,
    pub id: Option<String>,
    /// The session's `work.role`.
    pub role: Option<String>,
}

impl WorkFacts {
    /// Reads the fields from session metadata. The `work.link.*` keys win
    /// when any of them is present; the legacy `link.*` keys are the
    /// fallback. `None` when the metadata carries none of the fields.
    pub(crate) fn from_metadata(metadata: &BTreeMap<String, String>) -> Option<Self> {
        let prefix = if metadata.keys().any(|k| k.starts_with(WORK_PREFIX)) {
            WORK_PREFIX
        } else {
            LEGACY_PREFIX
        };
        let field = |key: &str| {
            metadata
                .get(key)
                .map(|v| sanitize(v))
                .filter(|v| !v.is_empty())
        };
        let facts = Self {
            provider: field(&format!("{prefix}provider")),
            kind: field(&format!("{prefix}kind")),
            id: field(&format!("{prefix}id")),
            role: field(ROLE_KEY),
        };
        (facts != Self::default()).then_some(facts)
    }
}

/// The Pohunek Work link of a session, ready to render as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkBadge {
    /// Abbreviated provider and kind plus the id, for example `GH PR #12`.
    pub link: String,
    /// The session's `work.role`, when set.
    pub role: Option<String>,
}

impl WorkBadge {
    /// Builds the badge from the Work facts. A session without a link id has
    /// no badge.
    pub(crate) fn from_facts(facts: &WorkFacts) -> Option<Self> {
        let id = facts.id.as_deref()?;
        let provider = facts.provider.as_deref().map(abbreviate_provider);
        let kind = facts.kind.as_deref().and_then(abbreviate_kind);
        let id = if id.chars().all(|c| c.is_ascii_digit()) {
            format!("#{id}")
        } else {
            id.to_owned()
        };
        let link = [provider, kind, Some(id)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        Some(Self {
            link,
            role: facts.role.clone(),
        })
    }

    #[cfg(test)]
    fn from_metadata(metadata: &BTreeMap<String, String>) -> Option<Self> {
        Self::from_facts(&WorkFacts::from_metadata(metadata)?)
    }
}

fn abbreviate_provider(provider: &str) -> String {
    match provider.to_ascii_lowercase().as_str() {
        "github" => "GH".to_owned(),
        "gitlab" => "GL".to_owned(),
        "linear" => "Linear".to_owned(),
        "jira" => "Jira".to_owned(),
        _ => provider.to_owned(),
    }
}

/// `None` for plain issues: the id alone already reads as an issue.
fn abbreviate_kind(kind: &str) -> Option<String> {
    match kind.to_ascii_lowercase().as_str() {
        "issue" => None,
        "pr" | "pull_request" | "pull-request" | "pullrequest" => Some("PR".to_owned()),
        "mr" | "merge_request" | "merge-request" | "mergerequest" => Some("MR".to_owned()),
        _ => Some(kind.to_owned()),
    }
}

/// Drops control and invisible format characters from untrusted metadata,
/// turns whitespace into single spaces, and trims the ends. Control
/// characters, general category Cf, default-ignorable characters and U+2800
/// are dropped; the presentation selectors U+FE0E and U+FE0F survive when the
/// character before them is an emoji.
pub(crate) fn sanitize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if c.is_whitespace() {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        } else if !is_invisible(c, out.chars().next_back()) {
            out.push(c);
        }
    }
    out.trim_end().to_owned()
}

/// Whether `c` stays out of a rendered text: a control character, in the
/// general category Cf, default-ignorable, or U+2800 BRAILLE PATTERN BLANK.
/// The presentation selectors are kept when the character before them, the
/// one already in the output, is an emoji.
pub(crate) fn is_invisible(c: char, previous: Option<char>) -> bool {
    if c.is_control() || is_format_char(c) {
        return true;
    }
    if is_default_ignorable(c) {
        let is_selector = matches!(c, TEXT_PRESENTATION_SELECTOR | EMOJI_PRESENTATION_SELECTOR);
        return !is_selector || !previous.is_some_and(is_emoji);
    }
    c == BRAILLE_PATTERN_BLANK
}

/// Whether `c` has the Unicode property Default_Ignorable_Code_Point: the
/// variation selectors, U+034F and the Hangul fillers among them.
fn is_default_ignorable(c: char) -> bool {
    CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}

/// Whether `c` has the Unicode property Emoji.
fn is_emoji(c: char) -> bool {
    CodePointSetData::new::<Emoji>().contains(c)
}

/// Whether `c` is in the Unicode general category Cf (format): bidi controls,
/// zero-width characters, the soft hyphen, tag characters and the like.
pub(crate) fn is_format_char(c: char) -> bool {
    CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::Format
}

/// Clips `text` to at most `max_chars` characters, ending with an ellipsis
/// when it was cut.
pub fn clip_display(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut clipped: String = text.chars().take(keep).collect();
    clipped.push(ELLIPSIS);
    clipped
}

/// Clips `text` to at most `max_chars` characters by replacing the middle with
/// an ellipsis, so both the start and the end of a path or id stay readable.
pub fn clip_middle(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let tail = keep / 2;
    let head = keep - tail;
    let mut clipped: String = text.chars().take(head).collect();
    clipped.push(ELLIPSIS);
    clipped.extend(text.chars().skip(count - tail));
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn work_keys_take_precedence_over_legacy_keys() {
        let badge = WorkBadge::from_metadata(&meta(&[
            ("work.link.provider", "github"),
            ("work.link.kind", "pull_request"),
            ("work.link.id", "12"),
            ("work.role", "implementer"),
            ("link.provider", "linear"),
            ("link.id", "ABC-1"),
        ]))
        .unwrap();
        assert_eq!(badge.link, "GH PR #12");
        assert_eq!(badge.role.as_deref(), Some("implementer"));
    }

    #[test]
    fn legacy_keys_apply_without_work_keys() {
        let badge = WorkBadge::from_metadata(&meta(&[
            ("link.provider", "linear"),
            ("link.kind", "issue"),
            ("link.id", "ABC-123"),
        ]))
        .unwrap();
        assert_eq!(badge.link, "Linear ABC-123");
        assert_eq!(badge.role, None);
    }

    #[test]
    fn no_link_id_means_no_badge() {
        assert_eq!(WorkBadge::from_metadata(&meta(&[("work.role", "x")])), None);
    }

    #[test]
    fn facts_follow_the_same_precedence_and_keep_a_role_without_a_link() {
        let facts = WorkFacts::from_metadata(&meta(&[
            ("work.link.provider", "github"),
            ("work.link.id", "12"),
            ("link.kind", "issue"),
            ("work.role", "reviewer"),
        ]))
        .unwrap();
        assert_eq!(facts.provider.as_deref(), Some("github"));
        assert_eq!(facts.kind, None);
        assert_eq!(facts.id.as_deref(), Some("12"));
        assert_eq!(facts.role.as_deref(), Some("reviewer"));
        let role_only = WorkFacts::from_metadata(&meta(&[("work.role", "x")])).unwrap();
        assert_eq!(role_only.id, None);
        assert_eq!(WorkFacts::from_metadata(&meta(&[("other", "x")])), None);
    }

    #[test]
    fn untrusted_values_are_single_line_plain_text() {
        let badge = WorkBadge::from_metadata(&meta(&[
            ("work.link.id", "A\nB\u{202E}\u{7}C"),
            ("work.link.provider", "weird"),
        ]))
        .unwrap();
        assert_eq!(badge.link, "weird A BC");
        assert_eq!(clip_display("abcdef", 4), "abc…");
    }

    #[test]
    fn sanitize_drops_every_invisible_format_character() {
        assert_eq!(sanitize("ab\u{E0041}\u{00AD}cd"), "abcd");
        assert_eq!(
            sanitize("a\u{0600}\u{180E}\u{2064}\u{FFF9}\u{1D173}\u{E0001}\u{E007F}b"),
            "ab"
        );
    }

    #[test]
    fn sanitize_drops_default_ignorable_characters() {
        assert_eq!(sanitize("ab\u{3164}\u{FE0F}\u{2800}\u{034F}cd"), "abcd");
        assert_eq!(
            sanitize("a\u{115F}\u{1160}\u{FFA0}\u{FE00}\u{E0100}b"),
            "ab"
        );
    }

    #[test]
    fn sanitize_keeps_a_presentation_selector_after_an_emoji() {
        assert_eq!(sanitize("\u{2764}\u{FE0F} ok"), "\u{2764}\u{FE0F} ok");
        assert_eq!(sanitize("x\u{FE0F}"), "x");
    }
}

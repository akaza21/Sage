use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize, de};

use sage_acp_protocol::contract::{BoundedVec, RequiredText, has_unsafe_display_character};
use sage_acp_protocol::file_diff::{DiffRef, SnapshotReadError, wire_counter};
use sage_core::limits::{ATTACHED_CONTEXT_LIMIT, ATTACHED_CONTEXT_NOTE_BYTES};

use sage_browser::BrowserElement;
use sage_images::attachment::ImageAttachedContext;

pub(crate) use super::attached_context_artifact::ArtifactAnnotationContext;

macro_rules! checked_on_read {
    ($context:ident) => {
        impl serde::Serialize for $context {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                Self::serialize(self, serializer)
            }
        }

        impl<'de> serde::Deserialize<'de> for $context {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let context = Self::deserialize(deserializer)?;
                context.check().map_err(serde::de::Error::custom)?;
                Ok(context)
            }
        }
    };
}
pub(crate) use checked_on_read;

pub(crate) fn trimmed<'de, D: Deserializer<'de>, const MAX: usize, const LINES: bool>(
    deserializer: D,
) -> Result<RequiredText<MAX>, D::Error> {
    let text = String::deserialize(deserializer)?;
    if text
        .chars()
        .any(|ch| !(LINES && ch == '\n') && has_unsafe_display_character(ch))
    {
        return Err(de::Error::custom(AttachedContextError::NoteContent));
    }
    RequiredText::new("attachedContextNote", text.trim()).map_err(de::Error::custom)
}

pub type AttachedContexts = BoundedVec<AttachedContext, ATTACHED_CONTEXT_LIMIT>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AttachedContext {
    TranscriptQuote(super::transcript_quote::TranscriptQuoteContext),
    DiffLineComment(DiffLineCommentContext),
    ArtifactAnnotation(ArtifactAnnotationContext),
    BrowserPage(BrowserPageContext),
    BrowserElement(BrowserElement),
    Image(ImageAttachedContext),
}

impl From<DiffLineCommentContext> for AttachedContext {
    fn from(value: DiffLineCommentContext) -> Self {
        Self::DiffLineComment(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserPageKind {
    #[serde(rename = "browserPage")]
    BrowserPage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, remote = "Self")]
pub struct BrowserPageContext {
    pub kind: BrowserPageKind,
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub text: String,
}

impl BrowserPageContext {
    fn check(&self) -> Result<(), &'static str> {
        let tab = self.tab_id.strip_prefix("browser-").unwrap_or_default();
        if tab.is_empty() || tab.starts_with('0') || !tab.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid browser tab");
        }
        let is_page = |url: url::Url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
        };
        if self.url.len() > 2048 || !url::Url::parse(&self.url).is_ok_and(is_page) {
            return Err("invalid browser page URL");
        }
        let unsafe_line = |text: &str| text.chars().any(has_unsafe_display_character);
        if self.title.len() > 256
            || unsafe_line(&self.title)
            || self.text.len() > 4096
            || self.text.split('\n').any(unsafe_line)
        {
            return Err("invalid browser page text");
        }
        Ok(())
    }
}

checked_on_read!(BrowserPageContext);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineSide {
    Old,
    New,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, remote = "Self")]
pub struct DiffLineCommentContext {
    pub kind: DiffLineCommentKind,
    pub diff_ref: DiffRef,
    pub side: DiffLineSide,
    #[serde(with = "wire_counter")]
    pub start_line: u64,
    #[serde(with = "wire_counter")]
    pub end_line: u64,
    #[serde(deserialize_with = "trimmed::<_, ATTACHED_CONTEXT_NOTE_BYTES, false>")]
    pub note: RequiredText<ATTACHED_CONTEXT_NOTE_BYTES>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLineCommentKind {
    #[serde(rename = "diffLineComment")]
    DiffLineComment,
}

impl DiffLineCommentContext {
    fn check(&self) -> Result<(), AttachedContextError> {
        self.diff_ref
            .validate()
            .map_err(AttachedContextError::Snapshot)?;
        if self.start_line == 0
            || self.end_line < self.start_line
            || self.end_line > i64::MAX as u64
        {
            return Err(AttachedContextError::LineRange);
        }
        let mut path = self.diff_ref.relative_path.chars();
        if path.any(has_unsafe_display_character) {
            return Err(AttachedContextError::PathContent);
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        if self.start_line == self.end_line {
            format!("{}:{}", self.diff_ref.relative_path, self.start_line)
        } else {
            format!(
                "{}:{}-{}",
                self.diff_ref.relative_path, self.start_line, self.end_line
            )
        }
    }
}

checked_on_read!(DiffLineCommentContext);

#[derive(Debug, thiserror::Error)]
pub enum AttachedContextError {
    #[error("attached context line range is invalid")]
    LineRange,
    #[error("attached context note contains forbidden display characters")]
    NoteContent,
    #[error("attached context path contains forbidden display characters")]
    PathContent,
    #[error("attached context snapshot identity is invalid")]
    Snapshot(SnapshotReadError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserElementRefusal {
    RepeatedNumber,
    Unredacted,
}

impl BrowserElementRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::RepeatedNumber => "Two page elements share a number; remove one.",
            Self::Unredacted => {
                "A page element no longer passes redaction; remove it and pick it again."
            }
        }
    }
}

pub fn admit_browser_elements(contexts: &AttachedContexts) -> Result<(), BrowserElementRefusal> {
    let elements: Vec<_> = contexts
        .as_slice()
        .iter()
        .filter_map(|context| match context {
            AttachedContext::BrowserElement(element) => Some(element),
            _ => None,
        })
        .collect();
    let mut ordinals = HashSet::new();
    if !elements
        .iter()
        .all(|element| ordinals.insert(element.ordinal))
    {
        return Err(BrowserElementRefusal::RepeatedNumber);
    }
    if elements
        .iter()
        .any(|element| sage_browser::redacted_element(element).is_err())
    {
        return Err(BrowserElementRefusal::Unredacted);
    }
    Ok(())
}

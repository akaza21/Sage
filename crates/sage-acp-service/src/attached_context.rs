use serde::{Deserialize, Deserializer, Serialize, de};

use sage_acp_protocol::contract::{
    BoundedVec, ContractError, RequiredText, has_unsafe_display_character,
};
use sage_acp_protocol::file_diff::{DiffRef, SnapshotReadError, wire_counter};
use sage_core::limits::{ATTACHED_CONTEXT_LIMIT, ATTACHED_CONTEXT_NOTE_BYTES};

use sage_browser::BrowserElement;
use sage_images::attachment::ImageAttachedContext;

pub(crate) use super::attached_context_artifact::ArtifactAnnotationContext;
pub use super::attached_context_render::effective_prompt;
use super::attached_context_render::{browser_elements, repeated_number};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPageContext {
    pub kind: BrowserPageKind,
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub text: String,
}

impl<'de> Deserialize<'de> for BrowserPageContext {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            kind: BrowserPageKind,
            tab_id: String,
            url: String,
            title: String,
            text: String,
        }
        let value = Wire::deserialize(deserializer)?;
        let number = value
            .tab_id
            .strip_prefix("browser-")
            .ok_or_else(|| de::Error::custom("invalid browser tab"))?;
        if number.is_empty()
            || number.starts_with('0')
            || !number.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(de::Error::custom("invalid browser tab"));
        }
        let url = url::Url::parse(&value.url).map_err(de::Error::custom)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || value.url.len() > 2048
        {
            return Err(de::Error::custom("invalid browser page URL"));
        }
        if value.title.len() > 256
            || value.title.chars().any(has_unsafe_display_character)
            || value.text.len() > 4096
            || value
                .text
                .chars()
                .any(|ch| ch != '\n' && has_unsafe_display_character(ch))
        {
            return Err(de::Error::custom("invalid browser page text"));
        }
        Ok(Self {
            kind: value.kind,
            tab_id: value.tab_id,
            url: value.url,
            title: value.title,
            text: value.text,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineSide {
    Old,
    New,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffLineCommentContext {
    pub kind: DiffLineCommentKind,
    pub diff_ref: DiffRef,
    pub side: DiffLineSide,
    #[serde(with = "wire_counter")]
    pub start_line: u64,
    #[serde(with = "wire_counter")]
    pub end_line: u64,
    pub note: RequiredText<ATTACHED_CONTEXT_NOTE_BYTES>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLineCommentKind {
    #[serde(rename = "diffLineComment")]
    DiffLineComment,
}

impl DiffLineCommentContext {
    fn new(
        kind: DiffLineCommentKind,
        diff_ref: DiffRef,
        side: DiffLineSide,
        start_line: u64,
        end_line: u64,
        note: String,
    ) -> Result<Self, AttachedContextError> {
        diff_ref
            .validate()
            .map_err(AttachedContextError::Snapshot)?;
        if start_line == 0 || end_line < start_line || end_line > i64::MAX as u64 {
            return Err(AttachedContextError::LineRange);
        }
        if diff_ref
            .relative_path
            .chars()
            .any(has_unsafe_display_character)
        {
            return Err(AttachedContextError::PathContent);
        }
        if note.chars().any(has_unsafe_display_character) {
            return Err(AttachedContextError::NoteContent);
        }
        let note = note.trim().to_owned();
        Ok(Self {
            kind,
            diff_ref,
            side,
            start_line,
            end_line,
            note: RequiredText::new("attachedContextNote", note)
                .map_err(AttachedContextError::Contract)?,
        })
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

    pub fn validate_line_exists(
        &self,
        old_text: &str,
        new_text: &str,
    ) -> Result<(), AttachedContextError> {
        let selected = match self.side {
            DiffLineSide::Old => old_text,
            DiffLineSide::New => new_text,
        };
        let line_count = if selected.is_empty() {
            0
        } else {
            selected.split_inclusive('\n').count() as u64
        };
        if self.end_line > line_count {
            return Err(AttachedContextError::LineRange);
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for DiffLineCommentContext {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct WireContext {
            kind: DiffLineCommentKind,
            diff_ref: DiffRef,
            side: DiffLineSide,
            #[serde(with = "wire_counter")]
            start_line: u64,
            #[serde(with = "wire_counter")]
            end_line: u64,
            note: String,
        }
        let value = WireContext::deserialize(deserializer)?;
        Self::new(
            value.kind,
            value.diff_ref,
            value.side,
            value.start_line,
            value.end_line,
            value.note,
        )
        .map_err(de::Error::custom)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AttachedContextError {
    #[error("attached context violates its bounded contract")]
    Contract(ContractError),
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
    let elements = browser_elements(contexts);
    if repeated_number(&elements) {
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

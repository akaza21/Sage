use sage_acp_protocol::{
    contract::{RequiredText, has_unsafe_display_character},
    file_diff::wire_counter,
};
use serde::{Deserialize, Serialize};

use super::attached_context::{AttachedContextError, checked_on_read, trimmed};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArtifactAnnotationKind {
    #[serde(rename = "artifactAnnotation")]
    ArtifactAnnotation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, remote = "Self")]
pub struct ArtifactAnnotationContext {
    pub kind: ArtifactAnnotationKind,
    pub artifact_id: String,
    pub annotation_id: String,
    pub title: String,
    #[serde(with = "wire_counter")]
    pub version: u64,
    pub quote: String,
    pub anchor: String,
    #[serde(deserialize_with = "trimmed::<_, 2048, true>")]
    pub comment: RequiredText<2048>,
}

impl ArtifactAnnotationContext {
    fn check(&self) -> Result<(), String> {
        let valid_id = |id: &str| {
            let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
            (1..=64).contains(&id.len()) && id.bytes().all(plain)
        };
        if !valid_id(&self.artifact_id) || !valid_id(&self.annotation_id) {
            return Err("invalid artifact annotation identifier".into());
        }
        if !(1..=20).contains(&self.version) {
            return Err("invalid artifact version".into());
        }
        let one_line = |text: &str| !text.chars().any(has_unsafe_display_character);
        let lines = |text: &str| text.split('\n').all(one_line);
        let valid = (1..=160).contains(&self.title.len())
            && one_line(&self.title)
            && self.anchor.len() <= 256
            && one_line(&self.anchor)
            && !self.quote.trim().is_empty()
            && self.quote.len() <= 1024
            && lines(&self.quote);
        valid
            .then_some(())
            .ok_or_else(|| AttachedContextError::NoteContent.to_string())
    }
}

checked_on_read!(ArtifactAnnotationContext);

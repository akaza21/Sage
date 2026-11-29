use sage_acp_protocol::{
    contract::{RequiredText, has_unsafe_display_character},
    file_diff::wire_counter,
};
use serde::{Deserialize, Deserializer, Serialize, de};

use super::attached_context::AttachedContextError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArtifactAnnotationKind {
    #[serde(rename = "artifactAnnotation")]
    ArtifactAnnotation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactAnnotationContext {
    pub kind: ArtifactAnnotationKind,
    pub artifact_id: String,
    pub annotation_id: String,
    pub title: String,
    #[serde(with = "wire_counter")]
    pub version: u64,
    pub quote: String,
    pub anchor: String,
    pub comment: RequiredText<2048>,
}

impl ArtifactAnnotationContext {
    pub(crate) fn render_prompt(rendered: &mut String, items: &[&Self]) {
        rendered.push_str(
            "\n\nReview annotations on local Sage artifacts (use sage_read_artifact / sage_update_artifact to inspect and resolve addressed annotation IDs):",
        );
        let json = |text: &str| serde_json::to_string(text).expect("string serialization");
        for item in items {
            rendered.push_str(&format!(
                "\n- Artifact {} (id={}, annotationId={}, version=v{}, anchor={})\n  Selected quote (JSON-quoted): {}\n  User comment (JSON-quoted): {}",
                json(&item.title),
                item.artifact_id,
                item.annotation_id,
                item.version,
                json(&item.anchor),
                json(&item.quote),
                json(item.comment.as_str()),
            ));
        }
    }
}

impl<'de> Deserialize<'de> for ArtifactAnnotationContext {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            kind: ArtifactAnnotationKind,
            artifact_id: String,
            annotation_id: String,
            title: String,
            #[serde(with = "wire_counter")]
            version: u64,
            quote: String,
            anchor: String,
            comment: String,
        }
        let wire = Wire::deserialize(deserializer)?;
        let valid_id = |id: &str| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        if !valid_id(&wire.artifact_id) || !valid_id(&wire.annotation_id) {
            return Err(de::Error::custom("invalid artifact annotation identifier"));
        }
        if wire.version == 0 || wire.version > 20 {
            return Err(de::Error::custom("invalid artifact version"));
        }
        if wire.title.is_empty()
            || wire.title.len() > 160
            || wire.title.chars().any(has_unsafe_display_character)
            || wire.anchor.len() > 256
            || wire.anchor.chars().any(has_unsafe_display_character)
            || wire.quote.trim().is_empty()
            || wire.quote.len() > 1024
            || wire
                .quote
                .chars()
                .any(|c| c != '\n' && has_unsafe_display_character(c))
            || wire
                .comment
                .chars()
                .any(|c| c != '\n' && has_unsafe_display_character(c))
        {
            return Err(de::Error::custom(
                AttachedContextError::NoteContent.to_string(),
            ));
        }
        Ok(Self {
            kind: wire.kind,
            artifact_id: wire.artifact_id,
            annotation_id: wire.annotation_id,
            title: wire.title,
            version: wire.version,
            quote: wire.quote,
            anchor: wire.anchor,
            comment: RequiredText::new("artifactAnnotationComment", wire.comment.trim())
                .map_err(de::Error::custom)?,
        })
    }
}

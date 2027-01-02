//! What the card of an Artifact says, read from the tool call that wrote it.

use std::collections::HashMap;
use std::sync::Arc;

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ItemProjection};
use serde_json::Value;

use super::super::tool_families::canonical_artifact_mutation_tool;
use super::preview::{
    ArtifactCardPreview, extract_artifact_preview, extract_artifact_preview_with_truncation,
};
use crate::agent::artifact_surface::{ChatArtifact, hash_artifact_sha256_hex, hash_artifact_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactCardStatus {
    Creating,
    Updating,
    Completed,
    Failed,
    Stopped,
}

/// Lightweight per-artifact catalog metadata used to enrich inline chat cards without cloning
/// full artifact bodies or hashing on every transcript render (`A2`, `A3`).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactCardMeta {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
    pub language: Option<String>,
    pub version: Option<u32>,
    /// Populated strictly for `HTML` artifacts for `HtmlThumbCache` lookup.
    pub html_content_hash: Option<u64>,
    /// Compact bounded visual preview extracted once per artifact revision.
    pub preview: Option<Arc<ArtifactCardPreview>>,
}

impl ArtifactCardMeta {
    pub fn from_chat_artifact(art: &ChatArtifact) -> Self {
        let kind = normalize_artifact_kind(art.kind);
        let language = (!art.lang.trim().is_empty()).then(|| art.lang.clone());
        let has_body = !art.is_metadata_only();
        let html_content_hash = if kind == "HTML" {
            if has_body {
                Some(hash_artifact_text(&art.markdown))
            } else {
                art.content_sha256().and_then(hash_artifact_sha256_hex)
            }
        } else {
            None
        };
        let preview = has_body
            .then(|| extract_artifact_preview(kind, language.as_deref(), &art.markdown))
            .flatten()
            .map(Arc::new);
        Self {
            id: art.id.clone(),
            title: art.title.clone(),
            kind,
            language,
            version: (art.version > 0).then_some(art.version),
            html_content_hash,
            preview,
        }
    }
}

pub fn build_artifact_card_meta_map(items: &[ChatArtifact]) -> HashMap<String, ArtifactCardMeta> {
    items
        .iter()
        .map(|a| (a.id.clone(), ArtifactCardMeta::from_chat_artifact(a)))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactCardModel {
    pub artifact_id: Option<String>,
    pub title: String,
    pub kind: &'static str,
    pub language: Option<String>,
    pub version: Option<u32>,
    pub content_hash: Option<u64>,
    pub preview: Option<Arc<ArtifactCardPreview>>,
    pub status: ArtifactCardStatus,
    pub clickable: bool,
}

impl ArtifactCardModel {
    pub fn subtitle(&self) -> String {
        match self.status {
            ArtifactCardStatus::Creating => "Creating…".to_owned(),
            ArtifactCardStatus::Updating => "Updating…".to_owned(),
            ArtifactCardStatus::Failed => "Failed".to_owned(),
            ArtifactCardStatus::Stopped => "Stopped".to_owned(),
            ArtifactCardStatus::Completed => match self.version {
                Some(v) if v > 1 => format!("{} · Updated", self.kind),
                _ => self.kind.to_owned(),
            },
        }
    }
}

/// Normalizes any wire or catalog artifact kind string into its display label across all 10 kinds.
pub fn normalize_artifact_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "markdown" | "md" | "doc" => "Markdown",
        "code" | "source" => "Code",
        "mermaid" | "mmd" => "Mermaid",
        "svg" => "SVG",
        "html" | "htm" => "HTML",
        "csv" | "tsv" | "table" => "CSV",
        "image" | "img" | "png" | "jpg" | "jpeg" | "webp" | "gif" => "Image",
        "audio" | "mp3" | "wav" | "ogg" | "flac" => "Audio",
        "video" | "mp4" | "webm" | "mov" => "Video",
        "widget" => "Widget",
        "plan" => "Plan",
        "diagram" => "Diagram",
        "note" => "Note",
        _ => "Artifact",
    }
}

/// Returns `true` when `item` is an artifact mutation tool call (`create`/`update`/`patch`).
pub fn is_artifact_card_item(item: &ItemProjection) -> bool {
    matches!(
        &item.content,
        ItemContent::ToolCall { presentation, .. }
            if canonical_artifact_mutation_tool(presentation).is_some()
    )
}

/// Returns `true` for artifact mutation calls hoisted outside the collapsed turn work drawer.
pub fn is_hoisted_artifact_card_item(item: &ItemProjection) -> bool {
    is_artifact_card_item(item)
        && !matches!(
            item.tool_state,
            Some(ToolState::Failed | ToolState::Declined | ToolState::Cancelled)
        )
}

#[derive(Default)]
struct ParsedFields {
    artifact_id: Option<String>,
    title: Option<String>,
    kind: Option<String>,
    language: Option<String>,
    content: Option<String>,
    content_truncated: bool,
    version: Option<u32>,
}

fn partial_str(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut rest = raw;
    while let Some(pos) = rest.find(&needle) {
        rest = &rest[pos + needle.len()..];
        let Some(quoted) = rest
            .trim_start()
            .strip_prefix(':')
            .and_then(|s| s.trim_start().strip_prefix('"'))
        else {
            continue;
        };
        let (mut out, mut chars) = (String::new(), quoted.chars());
        while let Some(ch) = chars.next() {
            match ch {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(c) => out.push(c),
                    None => break,
                },
                c => out.push(c),
            }
        }
        if !out.trim().is_empty() {
            return Some(out.trim().to_owned());
        }
    }
    None
}

fn partial_u32(raw: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{key}\"");
    let after = raw[raw.find(&needle)? + needle.len()..]
        .trim_start()
        .strip_prefix(':')?;
    after
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse::<u32>()
        .ok()
        .filter(|&v| v > 0)
}

impl ParsedFields {
    fn read(
        text: impl Fn(&str) -> Option<String>,
        version: Option<u32>,
        content_truncated: bool,
    ) -> Self {
        Self {
            artifact_id: text("artifact_id").or_else(|| text("id")),
            title: text("title"),
            kind: text("kind"),
            language: text("language"),
            content: text("content"),
            content_truncated,
            version: version.filter(|version| *version > 0),
        }
    }
}

/// Reads what a tool call says about its Artifact, also while the call is still being written.
fn parse_fields(raw: &str) -> ParsedFields {
    let raw = raw.trim();
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return ParsedFields::read(
            |key| partial_str(raw, key),
            partial_u32(raw, "version"),
            true,
        );
    };
    let fields = value.get("structuredContent").filter(|it| it.is_object());
    let fields = fields.unwrap_or(&value);
    let mut known = ["artifact_id", "id", "title", "kind", "version"].iter();
    if known.any(|key| fields.get(key).is_some()) {
        let text = |key: &str| {
            let text = fields.get(key)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let version = fields.get("version").and_then(Value::as_u64);
        return ParsedFields::read(text, version.and_then(|it| u32::try_from(it).ok()), false);
    }
    let inner = value.pointer("/content/0/text").and_then(Value::as_str);
    match inner.filter(|inner| inner.trim() != raw) {
        Some(inner) => parse_fields(inner),
        None => ParsedFields::read(
            |key| partial_str(raw, key),
            partial_u32(raw, "version"),
            true,
        ),
    }
}

/// The version is the one this call wrote, not a newer one from `catalog`.
pub fn extract_artifact_card_model(
    item: &ItemProjection,
    catalog: &HashMap<String, ArtifactCardMeta>,
) -> Option<ArtifactCardModel> {
    let ItemContent::ToolCall {
        presentation,
        input_summary,
        output_summary,
    } = &item.content
    else {
        return None;
    };
    let tool_name = canonical_artifact_mutation_tool(presentation)?;
    let output = parse_fields(output_summary.as_ref().map_or("", |text| text.as_str()));
    let input = parse_fields(input_summary.as_ref().map_or("", |text| text.as_str()));
    let artifact_id = output.artifact_id.or(input.artifact_id);
    let saved = artifact_id.as_deref().and_then(|id| catalog.get(id));
    let kind = output.kind.or(input.kind);
    let kind = kind.as_deref().or(saved.map(|saved| saved.kind));
    let kind = kind.map_or("Artifact", normalize_artifact_kind);
    let language = output
        .language
        .or(input.language)
        .or_else(|| saved.and_then(|saved| saved.language.clone()));
    let saved_title = saved.map(|saved| saved.title.clone());
    let title = saved_title
        .filter(|title| !title.trim().is_empty())
        .or(output.title)
        .or(input.title)
        .unwrap_or_else(|| match kind {
            "Artifact" => kind.to_owned(),
            _ => format!("{kind} artifact"),
        });
    let status = match item.tool_state {
        Some(ToolState::InProgress | ToolState::Pending | ToolState::WaitingForApproval) => {
            if matches!(
                tool_name,
                "sage_create_artifact" | "sage_publish_file_artifact"
            ) {
                ArtifactCardStatus::Creating
            } else {
                ArtifactCardStatus::Updating
            }
        }
        Some(ToolState::Failed) => ArtifactCardStatus::Failed,
        Some(ToolState::Declined | ToolState::Cancelled) => ArtifactCardStatus::Stopped,
        Some(ToolState::Completed) | None => ArtifactCardStatus::Completed,
    };
    let was_written = !matches!(
        status,
        ArtifactCardStatus::Failed | ArtifactCardStatus::Stopped
    );
    let saved_at_version = saved.filter(|s| match (output.version, s.version) {
        (Some(call_v), Some(saved_v)) => call_v == saved_v,
        (None, _) | (_, None) => true,
    });
    let saved_preview = saved_at_version.and_then(|s| s.preview.clone());
    let from_call = (!input.content_truncated)
        .then_some(input.content.as_deref())
        .flatten()
        .and_then(|c| {
            extract_artifact_preview_with_truncation(kind, language.as_deref(), c, false)
                .map(Arc::new)
        });
    let preview = if input.content_truncated {
        saved_preview.or_else(|| {
            input.content.as_deref().and_then(|c| {
                extract_artifact_preview_with_truncation(kind, language.as_deref(), c, true)
                    .map(Arc::new)
            })
        })
    } else {
        from_call.or(saved_preview)
    };
    let content_hash = (kind == "HTML")
        .then(|| {
            input
                .content
                .as_deref()
                .filter(|_| !input.content_truncated)
                .map(hash_artifact_text)
                .or_else(|| saved_at_version.and_then(|s| s.html_content_hash))
        })
        .flatten();
    Some(ArtifactCardModel {
        title,
        kind,
        language,
        version: output.version,
        content_hash,
        preview,
        status,
        clickable: artifact_id.is_some() && (was_written || saved.is_some()),
        artifact_id,
    })
}

/// One card for each Artifact a turn wrote, with the last version of it.
pub fn collect_turn_artifact_cards<'a>(
    items: &[&'a ItemProjection],
    catalog: &HashMap<String, ArtifactCardMeta>,
) -> Vec<(&'a ItemProjection, ArtifactCardModel)> {
    super::cache::collect_turn_cards_with(items, |item| extract_artifact_card_model(item, catalog))
}

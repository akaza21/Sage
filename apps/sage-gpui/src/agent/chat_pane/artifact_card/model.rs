//! Pure cross-harness artifact tool card extraction, normalization, HTML-only metadata lookup,
//! and collapsed-turn `artifact_id` deduplication (`ARTIFACT-INLINE-CARD-1`).

use std::collections::HashMap;

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ItemProjection};
use serde_json::Value;

use super::super::tool_families::canonical_artifact_mutation_tool;
use crate::agent::artifact_surface::{ChatArtifact, hash_artifact_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactCardStatus {
    Creating,
    Updating,
    Completed,
    Failed,
    Stopped,
}

/// Lightweight per-artifact catalog metadata used to enrich inline chat cards without cloning
/// non-HTML bodies or hashing on every transcript render (`A2`, `A3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactCardMeta {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
    pub language: Option<String>,
    /// Populated strictly for `HTML` artifacts for `HtmlThumbCache` lookup.
    pub html_content_hash: Option<u64>,
}

impl ArtifactCardMeta {
    pub fn from_chat_artifact(art: &ChatArtifact) -> Self {
        let kind = normalize_artifact_kind(art.kind);
        let html_content_hash = (kind == "HTML").then(|| hash_artifact_text(&art.markdown));
        Self {
            id: art.id.clone(),
            title: art.title.clone(),
            kind,
            language: (!art.lang.trim().is_empty()).then(|| art.lang.clone()),
            html_content_hash,
        }
    }
}

pub fn build_artifact_card_meta_map(items: &[ChatArtifact]) -> HashMap<String, ArtifactCardMeta> {
    items
        .iter()
        .map(|a| (a.id.clone(), ArtifactCardMeta::from_chat_artifact(a)))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactCardModel {
    pub tool_name: &'static str,
    pub artifact_id: Option<String>,
    pub title: String,
    pub kind: &'static str,
    pub language: Option<String>,
    pub version: Option<u32>,
    pub content_hash: Option<u64>,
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
                Some(v) if v > 1 => format!("{} · Updated to v{v}", self.kind),
                Some(v) => format!("{} · v{v}", self.kind),
                None => self.kind.to_owned(),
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

fn parse_fields(raw: &str) -> ParsedFields {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedFields::default();
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(obj) = val
            .as_object()
            .and_then(|o| {
                o.get("structuredContent")
                    .and_then(Value::as_object)
                    .or(Some(o))
            })
            .filter(|o| {
                ["artifact_id", "id", "title", "kind", "version"]
                    .iter()
                    .any(|k| o.contains_key(*k))
            })
        {
            let s = |k| {
                obj.get(k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(ToOwned::to_owned)
            };
            let version = obj
                .get("version")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0);
            return ParsedFields {
                artifact_id: s("artifact_id").or_else(|| s("id")),
                title: s("title"),
                kind: s("kind"),
                language: s("language"),
                version,
            };
        }
        if let Some(inner) = val
            .pointer("/content/0/text")
            .and_then(Value::as_str)
            .filter(|s| s.trim() != trimmed)
        {
            return parse_fields(inner);
        }
    }
    ParsedFields {
        artifact_id: partial_str(trimmed, "artifact_id").or_else(|| partial_str(trimmed, "id")),
        title: partial_str(trimmed, "title"),
        kind: partial_str(trimmed, "kind"),
        language: partial_str(trimmed, "language"),
        version: partial_u32(trimmed, "version"),
    }
}

/// Extracts a normalized `ArtifactCardModel` from a tool call item, enriching from per-chat
/// `catalog` metadata without borrowing a newer catalog version for historical calls (`A9`).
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
    let out = output_summary
        .as_ref()
        .map(|s| parse_fields(s.as_str()))
        .unwrap_or_default();
    let inp = input_summary
        .as_ref()
        .map(|s| parse_fields(s.as_str()))
        .unwrap_or_default();
    let artifact_id = out.artifact_id.or(inp.artifact_id);
    let hit = artifact_id.as_deref().and_then(|id| catalog.get(id));
    let kind = out
        .kind
        .as_deref()
        .or(inp.kind.as_deref())
        .or_else(|| hit.map(|a| a.kind))
        .map(normalize_artifact_kind)
        .unwrap_or("Artifact");
    let language = out
        .language
        .or(inp.language)
        .or_else(|| hit.and_then(|a| a.language.clone()));
    let title = hit
        .map(|a| a.title.as_str())
        .filter(|t| !t.trim().is_empty())
        .map(ToOwned::to_owned)
        .or(out.title)
        .or(inp.title)
        .unwrap_or_else(|| {
            if kind == "Artifact" {
                "Artifact".to_owned()
            } else {
                format!("{kind} artifact")
            }
        });
    let status = match item.tool_state {
        Some(ToolState::InProgress | ToolState::Pending | ToolState::WaitingForApproval) => {
            if tool_name == "sage_create_artifact" {
                ArtifactCardStatus::Creating
            } else {
                ArtifactCardStatus::Updating
            }
        }
        Some(ToolState::Failed) => ArtifactCardStatus::Failed,
        Some(ToolState::Declined | ToolState::Cancelled) => ArtifactCardStatus::Stopped,
        Some(ToolState::Completed) | None => ArtifactCardStatus::Completed,
    };
    let clickable = match status {
        ArtifactCardStatus::Failed | ArtifactCardStatus::Stopped => {
            artifact_id.is_some() && hit.is_some()
        }
        _ => artifact_id.is_some(),
    };
    Some(ArtifactCardModel {
        tool_name,
        artifact_id,
        title,
        kind,
        language,
        version: out.version,
        content_hash: hit.and_then(|a| a.html_content_hash),
        status,
        clickable,
    })
}

/// Collects hoisted artifact cards for a collapsed turn, deduplicated by `artifact_id` while
/// keeping the latest version `vN` produced in that turn.
pub fn collect_turn_artifact_cards<'a>(
    items: &[&'a ItemProjection],
    catalog: &HashMap<String, ArtifactCardMeta>,
) -> Vec<(&'a ItemProjection, ArtifactCardModel)> {
    let mut out: Vec<(&'a ItemProjection, ArtifactCardModel)> = Vec::new();
    for &item in items {
        if !is_hoisted_artifact_card_item(item) {
            continue;
        }
        let Some(model) = extract_artifact_card_model(item, catalog) else {
            continue;
        };
        if let Some(aid) = model.artifact_id.as_deref()
            && let Some(slot) = out
                .iter_mut()
                .find(|(_, m)| m.artifact_id.as_deref() == Some(aid))
        {
            *slot = (item, model);
        } else {
            out.push((item, model));
        }
    }
    out
}

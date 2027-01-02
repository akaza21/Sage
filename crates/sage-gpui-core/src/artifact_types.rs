//! Core chat artifact data type, plan markdown extraction, and turn artifact collector
//! (layered strictly below `artifact_catalog` to avoid module cycles).

use sage_acp_core::UnsavedArtifact;
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
use sage_acp_store::{ItemContent, ItemProjection, TextRole, ToolPresentation, TurnProjection};

use crate::agent_shared::artifact_model::{
    ArtifactOrigin, extract_markdown_headings, mermaid_artifact_title, plan_title,
    svg_artifact_title,
};
use crate::mermaid_fence::{MarkdownSegment, is_supported_mermaid_header, split_mermaid_blocks};

pub const UNSAVED_ARTIFACT_PREFIX: &str = "unsaved-";

pub fn proposed_plan(item: &ItemProjection) -> Option<&str> {
    match &item.content {
        ItemContent::Plan {
            markdown: Some(plan),
            ..
        } => Some(plan.as_str().trim()).filter(|plan| !plan.is_empty()),
        _ => None,
    }
}

pub fn plan_markdown(item: &ItemProjection) -> Option<&str> {
    match &item.content {
        ItemContent::ToolCall {
            presentation:
                ToolPresentation::SwitchMode {
                    plan_markdown: Some(plan),
                    ..
                },
            ..
        } => Some(plan.as_str().trim()).filter(|plan| !plan.is_empty()),
        _ => proposed_plan(item),
    }
}

pub fn unsaved_id(unsaved: &UnsavedArtifact) -> String {
    let id = unsaved.artifact_id.clone();
    id.unwrap_or_else(|| format!("{UNSAVED_ARTIFACT_PREFIX}{}", unsaved.tool_call_id))
}

#[derive(Debug, Clone)]
pub struct ChatArtifact {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
    pub lang: String,
    pub markdown: String,
    pub version: u32,
    pub version_count: u32,
    pub summary: Option<String>,
    pub from_db: bool,
    pub origin: ArtifactOrigin,
    pub origin_turn: Option<(String, usize)>,
    pub origin_anchor: Option<String>,
    pub has_explicit_title: bool,
    pub history: Vec<String>,
}

impl ChatArtifact {
    pub fn is_metadata_only(&self) -> bool {
        matches!(self.origin, ArtifactOrigin::DbSummary { .. })
    }

    pub fn summary_unresolved_annotations(&self) -> usize {
        match &self.origin {
            ArtifactOrigin::DbSummary {
                unresolved_annotations,
                ..
            } => *unresolved_annotations,
            _ => 0,
        }
    }

    pub fn content_sha256(&self) -> Option<&str> {
        match &self.origin {
            ArtifactOrigin::DbSummary { content_sha256, .. } => content_sha256.as_deref(),
            _ => None,
        }
    }

    pub fn version_content(&self, version: u32) -> Option<&str> {
        self.history
            .get(usize::try_from(version.checked_sub(1)?).ok()?)
            .map(String::as_str)
    }

    pub fn badge_label(&self) -> Option<(String, bool)> {
        if matches!(self.origin, ArtifactOrigin::Writing { .. }) {
            let v = self.version.max(self.version_count);
            return Some((
                if v >= 2 {
                    format!("v{v}…")
                } else {
                    "Live".into()
                },
                true,
            ));
        }
        (self.from_db || self.version_count >= 2)
            .then(|| (format!("v{}", self.version.max(1)), false))
    }
}

pub fn collect_artifacts_from_turns(turns: &[TurnProjection]) -> Vec<ChatArtifact> {
    use TurnState::{Cancelled, Cancelling, Failed, Interrupted};
    let mut out = Vec::new();
    for turn in turns {
        let aborted = matches!(turn.state, Cancelled | Failed | Cancelling | Interrupted)
            || turn.terminal_reason.is_some();
        let turn_num = turn.ordinal as usize + 1;
        let turn_id = turn.id.as_str();
        let mut add = |id: String, title, has_explicit_title, kind, lang: &str, markdown| {
            out.push(ChatArtifact {
                origin_anchor: Some(id.clone()),
                id,
                title,
                kind,
                lang: lang.to_owned(),
                markdown,
                version: 1,
                version_count: 1,
                summary: None,
                from_db: false,
                origin: ArtifactOrigin::Transcript {
                    turn_id: turn_id.to_owned(),
                    turn_num,
                },
                origin_turn: Some((turn_id.to_owned(), turn_num)),
                has_explicit_title,
                history: Vec::new(),
            });
        };
        for item in turn.items.as_slice().iter().rev() {
            let id = item.id.as_str();
            if let Some(plan) =
                plan_markdown(item).filter(|_| item.lifecycle == ItemLifecycle::Completed)
            {
                let (title, explicit) = plan_title(plan);
                add(
                    id.to_owned(),
                    title,
                    explicit,
                    "Plan",
                    "markdown",
                    plan.to_owned(),
                );
                continue;
            }
            match &item.content {
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text,
                    ..
                } => {
                    let raw = text.as_str();
                    if !(raw.contains("```") || raw.contains("<svg")) {
                        continue;
                    }
                    let (mut heading, mut drawings) = (None, Vec::new());
                    for seg in split_mermaid_blocks(raw) {
                        match seg {
                            MarkdownSegment::Prose(md) => {
                                if let Some(h) = extract_markdown_headings(&md).pop() {
                                    heading = Some(h.text);
                                }
                            }
                            MarkdownSegment::Mermaid(s) if !s.trim().is_empty() => {
                                let (t, explicit) = mermaid_artifact_title(&s, heading.as_deref());
                                drawings.push(("mmd", "mermaid", t, explicit, s));
                            }
                            MarkdownSegment::Svg(s) if looks_like_svg(&s) => {
                                let (t, explicit) = svg_artifact_title(&s, heading.as_deref());
                                drawings.push(("svg", "svg", t, explicit, s));
                            }
                            _ => {}
                        }
                    }
                    for (idx, (tag, lang, title, explicit, src)) in
                        drawings.into_iter().enumerate().rev()
                    {
                        add(
                            format!("{id}-{tag}-{idx}"),
                            title,
                            explicit,
                            "Diagram",
                            lang,
                            src,
                        );
                    }
                }
                ItemContent::ExtensionMessage { label, text, .. } => {
                    let raw = text.as_str();
                    let (kind, lang) = if looks_like_svg(raw) {
                        ("Diagram", "svg")
                    } else if is_supported_mermaid_header(raw) {
                        ("Diagram", "mermaid")
                    } else if aborted {
                        continue;
                    } else {
                        ("Note", "markdown")
                    };
                    let title = label.as_str().to_owned();
                    add(id.to_owned(), title, false, kind, lang, raw.to_owned());
                }
                _ => {}
            }
        }
    }
    out
}

fn looks_like_svg(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    trimmed.starts_with("<svg") && trimmed.contains("</svg>")
}

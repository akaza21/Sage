//! Chat Artifacts collection (plans, Mermaid/SVG diagrams, markdown docs, extension notes)
//! plus harness-agnostic feedback dispatch, copy, reset, and safe workspace persistence.

use gpui::{ClipboardItem, Context};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, PlanEntryState, TextRole};

use sage_core::time::now_millis;

use crate::agent::chat_pane::annotations::{
    compose_annotations_feedback, send_annotations_feedback_to_active_composer,
};
use crate::mermaid::{
    MarkdownSegment, detect_mermaid_kind, is_supported_mermaid_header, split_mermaid_blocks,
};

use super::AgentRightPane;
use super::artifact_model::{
    ArtifactOrigin, SaveOutcome, compose_revision_prompt, suggest_artifact_path_for,
    validate_relative_artifact_path, write_artifact_file,
};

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
}

fn new_transcript_artifact(
    id: String,
    title: String,
    kind: &'static str,
    lang: &str,
    markdown: String,
    turn_id: &str,
    turn_num: usize,
) -> ChatArtifact {
    let tid = turn_id.to_owned();
    let anchor = id.clone();
    ChatArtifact {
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
            turn_id: tid.clone(),
            turn_num,
        },
        origin_turn: Some((tid, turn_num)),
        origin_anchor: Some(anchor),
    }
}

fn is_aborted_turn_state(state: TurnState) -> bool {
    matches!(
        state,
        TurnState::Cancelled | TurnState::Failed | TurnState::Cancelling | TurnState::Interrupted
    )
}

/// Collects explicit transcript artifacts from `turns` (ordered newest-first) using true
/// chronological turn numbers (`older_turns_count + turns.len() - t_idx`) (`V2`).
///
/// Only explicit structured artifacts (`ItemContent::Plan`, completed Mermaid/SVG diagrams, and
/// `ItemContent::ExtensionMessage`) are extracted; ordinary assistant prose (including partial
/// text from stopped/failed turns) is never scraped into synthetic `"Doc"` artifacts. Completed
/// plans and closed diagrams from a turn that was later stopped or failed are preserved.
pub(super) fn collect_artifacts_from_turns(
    turns: &[sage_acp_store::TurnProjection],
    older_turns_count: usize,
) -> Vec<ChatArtifact> {
    let mut out = Vec::new();
    let total_turns = older_turns_count.saturating_add(turns.len());
    for (t_idx, turn) in turns.iter().enumerate() {
        let aborted_turn = is_aborted_turn_state(turn.state) || turn.terminal_reason.is_some();
        let turn_num = total_turns.saturating_sub(t_idx).max(1);
        let turn_id = turn.id.as_str();
        for item in turn.items.as_slice().iter().rev() {
            match &item.content {
                ItemContent::Plan { entries, .. } if !entries.is_empty() => {
                    let mut md = String::from("### Plan\n\n");
                    for entry in entries.as_slice() {
                        let mark = match entry.state {
                            PlanEntryState::Completed => "x",
                            PlanEntryState::InProgress => "-",
                            PlanEntryState::Failed => "!",
                            _ => " ",
                        };
                        md.push_str(&format!("- [{mark}] {}\n", entry.label.as_str()));
                    }
                    out.push(new_transcript_artifact(
                        item.id.as_str().to_owned(),
                        format!("Turn {turn_num} Plan ({} steps)", entries.as_slice().len()),
                        "Plan",
                        "markdown",
                        md,
                        turn_id,
                        turn_num,
                    ));
                }
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text,
                    ..
                } => {
                    let raw = text.as_str();
                    if !(raw.contains("```") || raw.contains("<svg")) {
                        continue;
                    }
                    let mut diagrams: Vec<(&'static str, String)> = Vec::new();
                    for seg in split_mermaid_blocks(raw) {
                        match seg {
                            MarkdownSegment::Mermaid(src) if !src.trim().is_empty() => {
                                diagrams.push(("mermaid", src));
                            }
                            MarkdownSegment::Svg(src) if looks_like_svg(&src) => {
                                diagrams.push(("svg", src));
                            }
                            _ => {}
                        }
                    }
                    for (idx, (lang, src)) in diagrams.iter().enumerate().rev() {
                        let (id, title) = if *lang == "svg" {
                            (
                                format!("{}-svg-{idx}", item.id.as_str()),
                                format!("Turn {turn_num} SVG"),
                            )
                        } else {
                            (
                                format!("{}-mmd-{idx}", item.id.as_str()),
                                mermaid_artifact_title(src, turn_num),
                            )
                        };
                        out.push(new_transcript_artifact(
                            id,
                            title,
                            "Diagram",
                            lang,
                            src.clone(),
                            turn_id,
                            turn_num,
                        ));
                    }
                }
                ItemContent::ExtensionMessage { label, text, .. } => {
                    let raw = text.as_str();
                    let (kind, lang) = if looks_like_svg(raw) {
                        ("Diagram", "svg")
                    } else if looks_like_mermaid(raw) {
                        ("Diagram", "mermaid")
                    } else if aborted_turn {
                        continue;
                    } else {
                        ("Note", "markdown")
                    };
                    out.push(new_transcript_artifact(
                        item.id.as_str().to_owned(),
                        label.as_str().to_owned(),
                        kind,
                        lang,
                        raw.to_owned(),
                        turn_id,
                        turn_num,
                    ));
                }
                _ => {}
            }
        }
    }
    out
}

pub(super) fn suggest_artifact_path(art: &ChatArtifact) -> String {
    suggest_artifact_path_for(&art.title, art.lang.as_str())
}

fn mermaid_artifact_title(src: &str, turn_num: usize) -> String {
    let label = if is_supported_mermaid_header(src) {
        detect_mermaid_kind(src).unwrap_or("Mermaid")
    } else {
        "Mermaid"
    };
    format!("Turn {turn_num} {label}")
}

fn looks_like_mermaid(raw: &str) -> bool {
    is_supported_mermaid_header(raw)
}

fn looks_like_svg(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    trimmed.starts_with("<svg") && trimmed.contains("</svg>")
}

impl AgentRightPane {
    pub(super) fn resolve_active_artifact(
        &self,
        cx: &Context<Self>,
    ) -> Option<(String, ChatArtifact)> {
        let s = self.state.read(cx);
        let chat_id = s.active_chat_id.as_deref()?;
        let artifacts = self.resolved_artifacts(s);
        let is_previewable =
            |a: &&ChatArtifact| !matches!(a.origin, ArtifactOrigin::WorkspaceFile { .. });
        let art = self
            .selected_artifact_id
            .as_deref()
            .and_then(|id| artifacts.iter().find(|a| a.id == id && is_previewable(a)))
            .or_else(|| artifacts.iter().find(is_previewable))?
            .clone();
        Some((chat_id.to_owned(), art))
    }

    pub(super) fn send_artifact_feedback_to_chat(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let key = (chat_id.clone(), art.id.clone());
        let open_anns = self.artifact_annotations.open_items_for(&art.id);
        let ann_feedback = compose_annotations_feedback(&art.title, &open_anns);
        let draft_feedback = self.artifact_editor.drafts.get(&key).and_then(|d| {
            compose_revision_prompt(&art.title, art.kind, &d.original, &d.edited, &d.comments)
        });
        let prompt = match (draft_feedback, !ann_feedback.is_empty()) {
            (Some(rev), true) => format!("{rev}\n\n{ann_feedback}"),
            (Some(rev), false) => rev,
            (None, true) => ann_feedback,
            (None, false) => {
                self.artifact_toast("Make an edit or add a comment before sending.", false, cx);
                return;
            }
        };
        let sent = self.state.update(cx, |s, cx| {
            let running = s
                .chat_pages
                .get(&chat_id)
                .is_some_and(|l| l.view.cancellable_turn_id.is_some());
            if running {
                let queued = s.queue_prompt(&chat_id, prompt.clone(), cx);
                if queued {
                    s.push_toast("Queued artifact feedback for active chat.", false);
                    cx.notify();
                }
                queued
            } else if s
                .dispatch_prompt_to_chat(Some(chat_id.clone()), prompt.clone(), false, cx)
                .is_ok()
            {
                s.push_toast("Sent artifact feedback to chat.", false);
                cx.notify();
                true
            } else {
                false
            }
        });
        if !sent {
            send_annotations_feedback_to_active_composer(&self.state, prompt, cx);
            self.artifact_toast("Added artifact feedback to chat composer.", false, cx);
        }
        let now_ms = now_millis();
        let mut db_updates = Vec::with_capacity(open_anns.len());
        for ann in &open_anns {
            if self.artifact_annotations.store.resolve(&ann.id, now_ms) && art.from_db {
                db_updates.push((ann.id.clone(), true));
            }
        }
        if !db_updates.is_empty() {
            self.persist_resolve_annotations_async(art.id.clone(), db_updates, cx);
        }
        if let Some(draft) = self.artifact_editor.drafts.get_mut(&key) {
            draft.comments.clear();
            draft.original = draft.edited.clone();
        }
        self.artifact_editor.commenting_target = None;
        self.artifact_editor.commenting_quote = None;
        self.artifact_editor.comments_open = false;
        self.artifact_annotations.composer = None;
        cx.notify();
    }

    pub(super) fn save_artifact_to_workspace_with_overwrite(
        &mut self,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) {
        let confirmed_path = self.artifact_editor.pending_overwrite_path.take();
        let raw_path = if overwrite {
            let Some(path) = confirmed_path else {
                return;
            };
            path
        } else {
            self.artifact_editor
                .save_path_input
                .read(cx)
                .value()
                .to_string()
        };
        let rel_path = match validate_relative_artifact_path(&raw_path) {
            Ok(p) => p,
            Err(msg) => {
                self.artifact_toast(msg, true, cx);
                return;
            }
        };
        let Some((chat_id, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let content = self
            .artifact_editor
            .draft_for(&chat_id, &art.id)
            .map(|d| d.edited.clone())
            .unwrap_or(art.markdown);
        let (project_id, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.runtime.clone(),
            )
        };
        let Some(project_id) = project_id else {
            self.artifact_toast("Open a project folder before saving.", true, cx);
            return;
        };
        let (expected_pid, rel_display) = (project_id.clone(), rel_path.clone());
        self.artifact_editor.save_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let ws = runtime
                        .primary_workspace(&project_id)
                        .map_err(|e| e.to_string())?;
                    match write_artifact_file(ws.root(), &rel_path, &content, overwrite)? {
                        SaveOutcome::AlreadyExists => Ok::<_, String>(None),
                        SaveOutcome::Written => Ok(Some(runtime.git_status(&project_id).ok())),
                    }
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.artifact_editor.save_task = None;
                match outcome {
                    Ok(None) => {
                        if pane.artifact_editor.save_form_open {
                            pane.artifact_editor.pending_overwrite_path = Some(rel_display);
                        }
                    }
                    Ok(Some(status)) => {
                        pane.artifact_editor.save_form_open = false;
                        pane.artifact_editor.pending_overwrite_path = None;
                        pane.state.update(cx, |st, cx| {
                            if let Some(repo) = status
                                && st
                                    .active_project
                                    .as_ref()
                                    .is_some_and(|p| p.id == expected_pid)
                            {
                                st.repositories = repo;
                                st.git_revision = st.git_revision.wrapping_add(1);
                            }
                            st.push_toast(format!("Saved artifact to {rel_display}"), false);
                            cx.notify();
                        });
                    }
                    Err(err) => pane.artifact_toast(format!("Save failed: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn reset_artifact_draft(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.artifact_editor.active_key.clone() else {
            return;
        };
        let Some(draft) = self.artifact_editor.drafts.get_mut(&key) else {
            return;
        };
        draft.original = draft.source_markdown.clone();
        draft.edited = draft.source_markdown.clone();
        draft.comments.clear();
        let original = draft.original.clone();
        self.artifact_editor.pending_sync_editor = Some(original);
        self.artifact_editor.commenting_target = None;
        self.artifact_editor.commenting_quote = None;
        self.artifact_editor.comments_open = false;
        self.artifact_toast("Reset artifact to agent output.", false, cx);
        cx.notify();
    }

    pub(super) fn copy_artifact_content(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let content = self
            .artifact_editor
            .draft_for(&chat_id, &art.id)
            .map(|d| d.edited.clone())
            .unwrap_or(art.markdown);
        self.copy_text_with_toast(content, "Copied artifact to clipboard.", cx);
    }

    pub(super) fn copy_text_with_toast(
        &mut self,
        text: String,
        toast: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.artifact_editor.open_menu = None;
        self.artifact_toast(toast, false, cx);
    }
}

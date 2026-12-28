use std::collections::HashSet;

use gpui::{AppContext as _, Context};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
use sage_acp_store::{ItemContent, TextRole, TurnProjection};

use crate::agent::chat_pane::annotations::{
    compose_annotations_feedback, stage_annotations_feedback_in_composer,
};
use crate::agent::chat_pane::plan_card::plan_markdown;
use crate::mermaid::{MarkdownSegment, is_supported_mermaid_header, split_mermaid_blocks};

use super::AgentRightPane;
use super::artifact_db_ops::AnnotationDbOp;
use super::artifact_model::{
    ArtifactOrigin, SaveOutcome, compose_revision_prompt, mermaid_artifact_title, plan_title,
    validate_relative_artifact_path,
};
use crate::ui::toast;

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

fn is_aborted_turn_state(state: TurnState) -> bool {
    matches!(
        state,
        TurnState::Cancelled | TurnState::Failed | TurnState::Cancelling | TurnState::Interrupted
    )
}

pub(super) fn collect_artifacts_from_turns(turns: &[TurnProjection]) -> Vec<ChatArtifact> {
    let (mut out, mut plan_titles) = (Vec::new(), HashSet::new());
    for (idx, turn) in turns.iter().enumerate() {
        let aborted = is_aborted_turn_state(turn.state) || turn.terminal_reason.is_some();
        let turn_num = match turn.ordinal {
            0 => turns.len() - idx,
            ordinal => ordinal as usize,
        };
        let turn_id = turn.id.as_str();
        let mut add = |id: String, title, kind, lang: &str, markdown| {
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
            });
        };
        for item in turn.items.as_slice().iter().rev() {
            let id = item.id.as_str();
            if let Some(plan) =
                plan_markdown(item).filter(|_| item.lifecycle == ItemLifecycle::Completed)
            {
                let mut title = plan_title(plan, turn_num);
                if !plan_titles.insert(title.clone()) {
                    title.push_str(" (earlier)");
                }
                add(id.to_owned(), title, "Plan", "markdown", plan.to_owned());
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
                    let mut drawings = split_mermaid_blocks(raw);
                    drawings.retain(|s| {
                        matches!(s, MarkdownSegment::Mermaid(_) | MarkdownSegment::Svg(_))
                    });
                    for (idx, drawing) in drawings.into_iter().enumerate().rev() {
                        match drawing {
                            MarkdownSegment::Mermaid(src) if !src.trim().is_empty() => {
                                let title = mermaid_artifact_title(&src, turn_num);
                                add(format!("{id}-mmd-{idx}"), title, "Diagram", "mermaid", src);
                            }
                            MarkdownSegment::Svg(src) if looks_like_svg(&src) => {
                                let title = format!("Turn {turn_num} SVG");
                                add(format!("{id}-svg-{idx}"), title, "Diagram", "svg", src);
                            }
                            _ => {}
                        }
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
                    add(id.to_owned(), title, kind, lang, raw.to_owned());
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

impl AgentRightPane {
    pub(super) fn resolve_active_artifact(
        &self,
        cx: &Context<Self>,
    ) -> Option<(String, ChatArtifact)> {
        let s = self.state.read(cx);
        let chat_id = s.active_chat_id.as_deref()?;
        let artifacts = self.resolved_artifacts(s);
        let art = self.previewed_artifact(&artifacts)?.clone();
        Some((chat_id.to_owned(), art))
    }

    pub(super) fn previewed_artifact<'a>(
        &self,
        artifacts: &'a [ChatArtifact],
    ) -> Option<&'a ChatArtifact> {
        let selected = self.selected_artifact_id.as_ref();
        let mut previews = artifacts
            .iter()
            .filter(|a| !matches!(a.origin, ArtifactOrigin::WorkspaceFile { .. }));
        let first = previews.clone().next();
        previews.find(|a| Some(&a.id) == selected).or(first)
    }

    pub(super) fn send_artifact_feedback_to_chat(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let key = (chat_id.clone(), art.id.clone());
        let open_notes = self.artifact_annotations.store.open_notes_for(&art.id);
        let note_feedback = compose_annotations_feedback(&art.title, &open_notes);
        let draft_feedback = self.artifact_editor.drafts.get(&key).and_then(|d| {
            compose_revision_prompt(&art.title, art.kind, &d.original, &d.edited, &d.comments)
        });
        let prompt = match (draft_feedback, note_feedback) {
            (Some(rev), Some(notes)) => format!("{rev}\n\n{notes}"),
            (Some(feedback), None) | (None, Some(feedback)) => feedback,
            (None, None) => {
                let msg = "Make an edit or add a comment before sending.";
                toast(&self.state, msg, false, cx);
                return;
            }
        };
        let sent = self.state.update(cx, |s, cx| {
            let page = s.chat_pages.get(&chat_id);
            let running = page.is_some_and(|l| l.view.cancellable_turn_id.is_some());
            if running {
                return s.queue_comment(&chat_id, prompt.clone(), "artifact feedback", cx);
            }
            let sent = s
                .dispatch_prompt_to_chat(Some(chat_id), prompt.clone(), false, cx)
                .is_ok();
            if sent {
                s.push_toast("Sent artifact feedback to chat.", false);
                cx.notify();
            }
            sent
        });
        if !sent {
            let staged = stage_annotations_feedback_in_composer(
                &self.state,
                &art.id,
                &art.title,
                open_notes.len(),
                &prompt,
                cx,
            );
            let msg = if staged {
                "Added artifact feedback to chat composer (comments stay open until resolved)."
            } else {
                "Artifact feedback is already in the chat composer."
            };
            toast(&self.state, msg, false, cx);
            self.artifact_annotations.composer = None;
            cx.notify();
            return;
        }
        if !open_notes.is_empty() && self.can_enqueue_annotation_db_op(art.from_db, cx) {
            let store = &mut self.artifact_annotations.store;
            let resolved: Vec<_> = open_notes
                .into_iter()
                .filter_map(|note| Some((store.toggle_resolved(&note.id)?, note.id)))
                .map(|(resolved, id)| (id, resolved))
                .collect();
            if art.from_db && !resolved.is_empty() {
                self.enqueue_annotation_db_op(art.id, AnnotationDbOp::Resolve(resolved), cx);
            }
        }
        if let Some(draft) = self.artifact_editor.drafts.get_mut(&key) {
            draft.comments.clear();
            draft.original = draft.edited.clone();
        }
        self.artifact_editor.commenting_target = None;
        self.artifact_editor.comments_open = false;
        self.artifact_annotations.composer = None;
        cx.notify();
    }

    pub(super) fn save_artifact_to_workspace_with_overwrite(
        &mut self,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) {
        let editor = &mut self.artifact_editor;
        let confirmed_path = editor.pending_overwrite_path.take();
        let raw_path = if overwrite {
            confirmed_path
        } else {
            Some(editor.save_path_input.read(cx).value().to_string())
        };
        let Some(raw_path) = raw_path else {
            return;
        };
        let rel_path = match validate_relative_artifact_path(&raw_path) {
            Ok(p) => p,
            Err(msg) => {
                toast(&self.state, msg, true, cx);
                return;
            }
        };
        let Some((_, _, content)) = self.active_artifact_content(cx) else {
            return;
        };
        let (host_id, project_id, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_host_id(),
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.runtime.clone(),
            )
        };
        let Some(project_id) = project_id else {
            let msg = "Open a project folder before saving.";
            toast(&self.state, msg, true, cx);
            return;
        };
        let rel_display = rel_path.clone();
        self.artifact_editor.save_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    let written = runtime.save_artifact_file_for_host(
                        host_id,
                        &project_id,
                        &rel_path,
                        &content,
                        overwrite,
                    )?;
                    Ok::<_, String>(if written {
                        SaveOutcome::Written
                    } else {
                        SaveOutcome::AlreadyExists
                    })
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                let editor = &mut pane.artifact_editor;
                editor.save_task = None;
                match outcome {
                    Ok(SaveOutcome::AlreadyExists) if editor.save_form_open => {
                        editor.pending_overwrite_path = Some(rel_display);
                    }
                    Ok(SaveOutcome::AlreadyExists) => {}
                    Ok(SaveOutcome::Written) => {
                        editor.save_form_open = false;
                        editor.pending_overwrite_path = None;
                        let msg = format!("Saved artifact to {rel_display}");
                        toast(&pane.state, msg, false, cx);
                    }
                    Err(err) => toast(&pane.state, format!("Could not save: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn reset_artifact_draft(&mut self, cx: &mut Context<Self>) {
        let editor = &mut self.artifact_editor;
        let Some(draft) = (editor.active_key.as_ref()).and_then(|key| editor.drafts.get_mut(key))
        else {
            return;
        };
        draft.original.clone_from(&draft.source_markdown);
        draft.edited.clone_from(&draft.source_markdown);
        draft.comments.clear();
        editor.pending_sync_editor = Some(draft.source_markdown.clone());
        editor.commenting_target = None;
        self.artifact_editor.comments_open = false;
        toast(&self.state, "Reset artifact to agent output.", false, cx);
        cx.notify();
    }
}

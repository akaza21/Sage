use gpui::{AppContext as _, Context};

use crate::agent::chat_pane::annotations::{
    compose_annotations_feedback, stage_annotations_feedback_in_composer,
};
pub(super) use sage_gpui_core::artifact_types::ChatArtifact;
use sage_gpui_core::ui::toast;

use super::AgentRightPane;
use super::artifact_db_ops::AnnotationDbOp;
use super::artifact_model::{
    ArtifactOrigin, SaveOutcome, compose_revision_prompt, validate_relative_artifact_path,
};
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
        artifacts: &'a [std::sync::Arc<ChatArtifact>],
    ) -> Option<&'a ChatArtifact> {
        let selected = self.selected_artifact_id.as_ref();
        let can_preview = |a: &&std::sync::Arc<ChatArtifact>| {
            !matches!(a.origin, ArtifactOrigin::WorkspaceFile { .. })
                || super::artifact_model::workspace_file_has_preview(a.kind)
        };
        artifacts
            .iter()
            .find(|a| Some(&a.id) == selected && can_preview(a))
            .or_else(|| artifacts.iter().find(can_preview))
            .map(std::sync::Arc::as_ref)
    }

    pub(super) fn send_artifact_feedback_to_chat(&mut self, cx: &mut Context<Self>) {
        let Some((chat_id, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        let key = (chat_id.clone(), art.id.clone());
        let open_notes = self.artifact_annotations.store.open_notes_for(&art.id);
        let active_version = self
            .artifact_editor
            .selected_version
            .unwrap_or(art.version)
            .max(1);
        let db_id = art.from_db.then_some(art.id.as_str());
        let note_feedback = compose_annotations_feedback(&art.title, db_id, &open_notes);
        let draft_feedback = self.artifact_editor.drafts.get(&key).and_then(|d| {
            compose_revision_prompt(
                db_id,
                &art.title,
                art.kind,
                active_version,
                &d.original,
                &d.edited,
            )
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
            self.artifact_annotations.drop_unused_composers(cx);
            cx.notify();
            return;
        }
        if !open_notes.is_empty() && self.can_enqueue_annotation_db_op(art.from_db, cx) {
            let store = &mut self.artifact_annotations.store;
            let resolved: Vec<_> = open_notes
                .into_iter()
                .filter_map(|n| Some((n.id.clone(), store.toggle_resolved(&n.id)?)))
                .collect();
            if art.from_db && !resolved.is_empty() {
                self.enqueue_annotation_db_op(art.id, AnnotationDbOp::Resolve(resolved), cx);
            }
        }
        if let Some(draft) = self.artifact_editor.drafts.get_mut(&key) {
            draft.original = draft.edited.clone();
        }
        let typed = self.artifact_editor.comment_input.read(cx).value();
        if typed.trim().is_empty() {
            self.artifact_editor.commenting_target = None;
        }
        self.artifact_editor.comments_open = false;
        self.artifact_annotations.drop_unused_composers(cx);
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
                    let ok = runtime
                        .save_artifact_file_for_host(
                            host_id,
                            &project_id,
                            &rel_path,
                            &content,
                            overwrite,
                        )
                        .map_err(|e| e.public_message())?;
                    Ok::<_, String>(if ok {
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
                        (editor.save_form_open, editor.pending_overwrite_path) = (false, None);
                        toast(
                            &pane.state,
                            format!("Saved artifact to {rel_display}"),
                            false,
                            cx,
                        );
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
        editor.pending_sync_editor = Some(draft.source_markdown.clone());
        editor.commenting_target = None;
        self.artifact_editor.comments_open = false;
        toast(&self.state, "Reset artifact to agent output.", false, cx);
        cx.notify();
    }
}

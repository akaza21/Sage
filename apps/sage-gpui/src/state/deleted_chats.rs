use gpui::{Context, EventEmitter};
use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_workbench_store::CleanupOutcome;

use super::{WorkbenchState, composer_chips::drop_chip_thumbnails};

pub(crate) struct ChatForgotten(pub(crate) String);

impl EventEmitter<ChatForgotten> for WorkbenchState {}

impl WorkbenchState {
    pub fn purge_chat_ephemeral_state(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        self.cancel_dictation_for_chat(chat_id, cx);
        cx.emit(ChatForgotten(chat_id.to_owned()));
        self.discard_pending_send(chat_id);
        self.queued_prompts.remove(chat_id);
        self.async_refresh.unsent.edited_places.remove(chat_id);
        self.chat_selections.remove(chat_id);
        self.composer_attachments.remove(chat_id);
        for mut chip in self
            .composer_context_chips
            .remove(chat_id)
            .into_iter()
            .flatten()
        {
            drop_chip_thumbnails(&mut chip, cx);
        }
        self.restored_drafts.remove(chat_id);
        self.composer_drafts.remove(chat_id);
        self.set_plan_mode(chat_id, false);
        self.pinned_requests.remove(chat_id);
        self.forget_right_pane_tabs(chat_id, cx);
        self.html_thumb_cache.purge_chat(chat_id, cx);
        self.prune_chat_from_history(chat_id);
        if self.done_chat_ids.remove(chat_id) {
            let _ = self.runtime.set_chat_done(chat_id, false);
        }
    }

    pub(crate) fn forget_deleted_chats(
        &mut self,
        host_id: HostId,
        deleted: &[String],
        cx: &mut Context<Self>,
    ) {
        for chat_id in deleted {
            self.purge_chat_ephemeral_state(chat_id, cx);
            self.clear_review_if_chat(chat_id);
            let _ = self
                .runtime
                .settings()
                .unlink_cross_host_side_thread(chat_id);
            self.async_refresh
                .threads
                .list
                .unlink_cross_host_chat(chat_id);
        }
        self.undo_archive
            .take_if(|undo| deleted.contains(&undo.chat_id));
        self.reread_threads(host_id, cx);
        cx.notify();
    }

    pub(crate) fn refuse_to_remove(
        &mut self,
        name: &str,
        unsaved: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        let file = unsaved.shown_path();
        self.push_toast(
            format!("{name} has unsaved changes in {file}. Save or close that file first."),
            true,
        );
        cx.notify();
    }

    pub(crate) fn forget_removed_project(
        &mut self,
        project_id: &str,
        name: &str,
        removed: AppResult<CleanupOutcome>,
        cx: &mut Context<Self>,
    ) {
        let host_id = self.runtime.host_for_project(project_id);
        let refusal = removed.and_then(|outcome| {
            self.forget_deleted_chats(host_id, &outcome.deleted, cx);
            outcome.refusal.map_or(Ok(()), Err)
        });
        if let Err(error) = refusal {
            let why = error.public_message();
            self.push_toast(format!("{name} can't be removed: {why}"), true);
        } else {
            self.prune_project_editor_state(project_id);
            let _ = self.runtime.settings().clear_agent_chat_split(project_id);
            self.undo_archive
                .take_if(|undo| undo.project_id == project_id);
            if (self.active_project.as_ref()).is_some_and(|open| open.id == project_id) {
                self.active_chat_id = None;
                self.split_chats = None;
            }
            self.reread_threads(host_id, cx);
            self.push_toast(format!("Removed {name}"), false);
        }
        cx.notify();
    }
}

//! Per-chat `SessionAccessMode` persistence and SQLite restore (`CC3`).

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::{ChatSession, StoreError};

use super::{DRAFT_CHAT_KEY, NEW_THREAD_KEY, WorkbenchState, is_unsent_key};

fn asks_when_forgotten(binding: &str) -> Option<SessionAccessMode> {
    let binding = sage_acp_service::canonical_access_binding_key(binding);
    sage_acp_core::session_mode(binding, SessionAccessMode::Ask).map(|_| SessionAccessMode::Ask)
}

impl WorkbenchState {
    pub(super) fn persisted_access_mode_for(
        &self,
        session: Result<Option<&ChatSession>, &StoreError>,
        binding: &str,
        chat_id: &str,
    ) -> Option<SessionAccessMode> {
        let Ok(session) = session else {
            return asks_when_forgotten(binding);
        };
        self.runtime
            .settings()
            .newest_chat_access(chat_id, session.map_or(&[], |s| &s.chat_session_ids))
            .ok()
            .flatten()
            .map(|saved| sage_acp_core::usable_saved_mode(binding, saved))
            .or_else(|| {
                session
                    .filter(|s| s.chat_is_used)
                    .and_then(|_| asks_when_forgotten(binding))
            })
    }

    pub(super) fn push_live_chat_access_mode(
        &self,
        chat_key: &str,
        harness_id: Option<&str>,
        mode: SessionAccessMode,
        cx: &mut Context<Self>,
    ) {
        if is_unsent_key(chat_key) {
            return;
        }
        let Some(project_id) = self.strict_project_id_for_chat(chat_key) else {
            return;
        };
        let binding_id = harness_id
            .and_then(|hid| {
                self.harnesses
                    .iter()
                    .find(|h| h.id == hid)
                    .and_then(|h| h.binding_id.clone())
            })
            .or_else(|| {
                self.harness_for_chat(chat_key)
                    .and_then(|h| h.binding_id.clone())
            });
        let seq = self.runtime.begin_access_mode_update(
            &project_id,
            chat_key,
            binding_id.as_deref(),
            mode,
        );
        let rt = self.runtime.clone();
        let chat_id = chat_key.to_owned();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    rt.persist_chat_access_mode_if_current(
                        &project_id,
                        &chat_id,
                        binding_id.as_deref(),
                        mode,
                        seq,
                    )
                })
                .await;
            if let Err(err) = res {
                let _ = weak.update(cx, |s, cx| {
                    s.push_toast(format!("Failed to save access mode: {err}"), true);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn select_access_mode_for_chat(
        &mut self,
        chat_key: &str,
        mode: Option<SessionAccessMode>,
        cx: &mut Context<Self>,
    ) {
        let mut sel = self.selection_for_chat(chat_key);
        let harness_id = sel.harness_id.clone();
        sel.access_mode = mode;
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_access_mode = mode;
        }
        if chat_key == NEW_THREAD_KEY
            && let Some(own) = &mut self.new_thread.own_selection
        {
            own.access_mode = mode;
        }
        self.insert_chat_selection(chat_key.to_owned(), sel);
        if let Some(next_mode) = mode {
            self.push_live_chat_access_mode(chat_key, harness_id.as_deref(), next_mode, cx);
        }
        cx.notify();
    }
}

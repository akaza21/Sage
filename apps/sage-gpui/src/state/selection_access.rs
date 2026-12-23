//! Per-chat `SessionAccessMode` persistence and SQLite restore (`CC3`).

use gpui::Context;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_acp_service::access_rank;
use sage_acp_store::{ChatSession, StoreError};

use super::{DRAFT_CHAT_KEY, WorkbenchState};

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
        if chat_key == DRAFT_CHAT_KEY {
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
        self.insert_chat_selection(chat_key.to_owned(), sel);
        if let Some(next_mode) = mode {
            self.push_live_chat_access_mode(chat_key, harness_id.as_deref(), next_mode, cx);
        }
        cx.notify();
    }
}

pub fn repeated_access_mode(
    binding: &str,
    admitted: &[AccessModeCapability],
    ran_as: SessionAccessMode,
    current: SessionAccessMode,
) -> SessionAccessMode {
    use SessionAccessMode as M;
    let fits = |mode: M, limit: M| {
        let edits_unasked = sage_acp_core::asks_for_workspace_edits(binding)
            && (mode, limit) == (M::AcceptEdits, M::WorkspaceWrite);
        access_rank(mode) <= access_rank(limit) && !edits_unasked
    };
    if fits(current, ran_as) {
        return current;
    }
    if ran_as == M::Plan && sage_acp_core::plans_in_read_only(binding) {
        return M::Plan;
    }
    let modes = || admitted.iter().map(|mode| mode.id);
    modes()
        .filter(|mode| fits(*mode, ran_as) && fits(*mode, current))
        .max_by_key(|mode| access_rank(*mode))
        .or_else(|| modes().min_by_key(|mode| access_rank(*mode)))
        .unwrap_or(M::ReadOnly)
}

impl WorkbenchState {
    pub(super) fn repeat_with_access_of(
        &mut self,
        chat_id: &str,
        ran_as: Option<SessionAccessMode>,
        send: impl FnOnce(&mut Self),
    ) {
        if let Some(ran_as) = ran_as {
            self.repeated_turn_access.insert(chat_id.to_owned(), ran_as);
        }
        send(self);
        self.repeated_turn_access.remove(chat_id);
    }

    pub(super) fn no_wider_than_repeated_turn(
        &self,
        chat_key: &str,
        current: SessionAccessMode,
    ) -> SessionAccessMode {
        let Some(ran_as) = self.repeated_turn_access.get(chat_key) else {
            return current;
        };
        let harness = self.harness_for_chat(chat_key);
        let binding = harness.and_then(|h| h.binding_id.as_deref()).unwrap_or("");
        let admitted = harness.map_or(&[][..], |h| h.access_modes.as_slice());
        repeated_access_mode(binding, admitted, *ran_as, current)
    }
}

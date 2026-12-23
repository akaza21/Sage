//! Per-chat `SessionAccessMode` persistence and SQLite restore (`CC3`).

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::{ChatSession, StoreError};
use sage_domain::harness::HarnessDefinition;

use super::composer::{
    resolve_harness_access_mode, resolve_harness_switch_access_mode,
};
use super::{
    ChatComposerSelection, DRAFT_CHAT_KEY, NEW_THREAD_KEY, QueuedPrompt, WorkbenchState,
    is_unsent_key,
};

fn asks_when_forgotten(binding: &str) -> Option<SessionAccessMode> {
    let binding = sage_acp_service::canonical_access_binding_key(binding);
    sage_acp_core::session_mode(binding, SessionAccessMode::Ask).map(|_| SessionAccessMode::Ask)
}

fn harness_access_label(harness: Option<&HarnessDefinition>, mode: SessionAccessMode) -> String {
    harness
        .and_then(|h| h.access_modes.iter().find(|m| m.id == mode))
        .map(|m| m.label.clone())
        .unwrap_or_else(|| mode.label().to_owned())
}

pub(super) struct AccessStepDown {
    chosen: SessionAccessMode,
    used: SessionAccessMode,
    notice: String,
}

impl WorkbenchState {
    pub fn effective_access_mode(&self, plan_mode: bool) -> SessionAccessMode {
        let key = self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY);
        self.effective_access_mode_for(key, plan_mode)
    }

    pub fn effective_access_mode_for(&self, chat_key: &str, plan_mode: bool) -> SessionAccessMode {
        let sel = self.selection_for_chat(chat_key);
        let admitted = self
            .harness_for_chat(chat_key)
            .map(|h| h.access_modes.as_slice())
            .unwrap_or(&[]);
        resolve_harness_access_mode(admitted, sel.access_mode, plan_mode)
    }

    pub(super) fn turn_access_mode_for(
        &self,
        chat_key: &str,
        plan_mode: bool,
    ) -> SessionAccessMode {
        let plans = plan_mode
            && self
                .harness_for_chat(chat_key)
                .and_then(|h| h.binding_id.as_deref())
                .is_some_and(sage_acp_core::plans_in_read_only);
        if plans {
            SessionAccessMode::Plan
        } else {
            self.effective_access_mode_for(chat_key, plan_mode)
        }
    }

    pub fn set_plan_mode(&mut self, chat_key: &str, on: bool) {
        let was_on = if on {
            self.composer_plan_modes.insert(chat_key.to_owned(), true)
        } else {
            self.composer_plan_modes.remove(chat_key)
        };
        if !is_unsent_key(chat_key)
            && was_on.unwrap_or(false) != on
            && let Err(err) = self.runtime.settings().set_chat_planning(chat_key, on)
        {
            self.push_toast(
                format!("Couldn't save Plan mode for this chat: {err}"),
                true,
            );
        }
    }

    pub fn codex_refuses_edits_in(&self, chat_key: &str) -> bool {
        let plan_mode = self.composer_plan_modes.get(chat_key) == Some(&true);
        let mode = self.effective_access_mode_for(chat_key, plan_mode);
        self.harness_for_chat(chat_key).is_some_and(|harness| {
            (harness.access_modes.iter())
                .any(|m| m.id == mode && m.description == sage_acp_core::CODEX_REFUSES_EDITS)
        })
    }

    pub fn effective_access_label_for(&self, chat_key: &str, plan_mode: bool) -> String {
        let mode = self.effective_access_mode_for(chat_key, plan_mode);
        harness_access_label(self.harness_for_chat(chat_key), mode)
    }

    pub fn queued_access_label(&self, chat_id: &str, queued: &QueuedPrompt) -> String {
        let chosen = queued.harness_id.as_deref();
        let harness = chosen
            .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
            .or_else(|| self.harness_for_chat(chat_id));
        let mut label = harness_access_label(harness, queued.access_mode);
        if queued.plan_mode && queued.access_mode != SessionAccessMode::Plan {
            label.push_str(" · Plan");
        }
        label
    }

    pub(super) fn access_for_next_agent(
        &mut self,
        chat_key: &str,
        current: &ChatComposerSelection,
        agent: &str,
    ) -> (SessionAccessMode, Option<String>) {
        let chosen = self
            .access_step_downs
            .remove(chat_key)
            .filter(|step| current.access_mode == Some(step.used))
            .map_or_else(
                || self.effective_access_mode_for(chat_key, false),
                |step| step.chosen,
            );
        let agent = self.harnesses.iter().find(|listed| listed.id == agent);
        let next = resolve_harness_switch_access_mode(chosen, agent);
        if let Some(notice) = next.notice.clone() {
            let kept = &self.chat_selections;
            self.access_step_downs
                .retain(|key, _| kept.contains_key(key));
            let step = AccessStepDown {
                chosen,
                used: next.resolved_mode,
                notice,
            };
            self.access_step_downs.insert(chat_key.to_owned(), step);
        }
        (next.resolved_mode, next.notice)
    }

    pub(crate) fn is_access_stepped_down(&self, chat_key: &str, notice: &str) -> bool {
        self.access_step_downs
            .get(chat_key)
            .is_some_and(|step| step.notice == notice)
    }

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
        self.access_step_downs.remove(chat_key);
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

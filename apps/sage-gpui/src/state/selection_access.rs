//! Per-chat `SessionAccessMode` persistence and SQLite restore (`CC3`).

mod new_chats;
mod remote;

use std::collections::HashMap;

use gpui::Context;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_acp_service::access_rank;
use sage_acp_store::{ChatSession, StoreError};
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::id::HostId;

use self::remote::AccessChange;
use super::composer::{resolve_harness_access_mode, resolve_harness_switch_access_mode};
use super::{
    ChatComposerSelection, DRAFT_CHAT_KEY, NEW_THREAD_KEY, QueuedPrompt, WorkbenchState,
    is_unsent_key,
};
use crate::runtime::clamp_access_mode_to_host_max;

pub(super) fn asks_when_forgotten(binding: &str) -> Option<SessionAccessMode> {
    let binding = sage_acp_service::canonical_access_binding_key(binding);
    sage_acp_core::session_mode(binding, SessionAccessMode::Ask).map(|_| SessionAccessMode::Ask)
}

fn harness_access_label(harness: Option<&HarnessDefinition>, mode: SessionAccessMode) -> String {
    harness
        .and_then(|h| h.access_modes.iter().find(|m| m.id == mode))
        .map(|m| m.label.clone())
        .unwrap_or_else(|| mode.label().to_owned())
}

#[derive(Default)]
pub(super) struct AccessMemory {
    pub(super) notice: Option<u64>,
    pub(super) step_downs: HashMap<String, AccessStepDown>,
    pub(super) unpicked: HashMap<String, SessionAccessMode>,
    repeated_turns: HashMap<String, SessionAccessMode>,
    saving: HashMap<String, Option<AccessChange>>,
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

    pub fn clamp_access_mode_for_host(
        &self,
        host_id: HostId,
        mode: SessionAccessMode,
    ) -> SessionAccessMode {
        let HostId::Remote(iid) = host_id else {
            return mode;
        };
        if let Some(rec) = self.hosts.record_for(iid) {
            return clamp_access_mode_to_host_max(mode, rec.max_access_mode);
        }
        self.runtime.clamp_access_mode_for_host(host_id, mode)
    }
    pub fn effective_access_mode_for(&self, chat_key: &str, plan_mode: bool) -> SessionAccessMode {
        let sel = self.selection_for_chat(chat_key);
        let admitted = self
            .harness_for_chat(chat_key)
            .map(|h| h.access_modes.as_slice())
            .unwrap_or(&[]);
        let resolved = resolve_harness_access_mode(admitted, sel.access_mode, plan_mode);
        self.clamp_access_mode_for_host(self.host_id_for_chat(chat_key), resolved)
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
        let current = if plans {
            SessionAccessMode::Plan
        } else {
            self.effective_access_mode_for(chat_key, plan_mode)
        };
        let bounded = self.no_wider_than_repeated_turn(chat_key, current);
        self.clamp_access_mode_for_host(self.host_id_for_chat(chat_key), bounded)
    }

    pub fn set_plan_mode(&mut self, chat_key: &str, on: bool) {
        let was_on = if on {
            self.composer_plan_modes.insert(chat_key.to_owned(), true)
        } else {
            self.composer_plan_modes.remove(chat_key)
        };
        if was_on.unwrap_or(false) != on
            && let Err(err) = self.runtime.settings().set_chat_planning(chat_key, on)
        {
            self.push_toast(
                format!("Could not save Plan mode for this chat: {err}"),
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
        let is_unpicked = self.is_access_unpicked(chat_key, current);
        let has_saved_default = is_unpicked && self.default_access_of(current).is_some();
        let chosen = self
            .access_memory
            .step_downs
            .remove(chat_key)
            .filter(|step| current.access_mode == Some(step.used))
            .map_or_else(
                || match self.harness_for_chat(chat_key) {
                    Some(harness) if has_saved_default => {
                        resolve_harness_access_mode(&harness.access_modes, None, false)
                    }
                    _ => self.effective_access_mode_for(chat_key, false),
                },
                |step| step.chosen,
            );
        let agent = self.harnesses.iter().find(|listed| listed.id == agent);
        let next = resolve_harness_switch_access_mode(chosen, agent);
        if let Some(notice) = next.notice.clone() {
            let kept = &self.chat_selections;
            self.access_memory
                .step_downs
                .retain(|key, _| kept.contains_key(key));
            let step = AccessStepDown {
                chosen,
                used: next.resolved_mode,
                notice,
            };
            self.access_memory
                .step_downs
                .insert(chat_key.to_owned(), step);
        }
        if is_unpicked {
            self.remember_unpicked(chat_key, next.resolved_mode);
        }
        (next.resolved_mode, next.notice)
    }

    pub(super) fn drop_wider_unsent_access(&mut self) {
        self.access_memory.step_downs.remove(DRAFT_CHAT_KEY);
        let chosen = self.effective_access_mode_for(DRAFT_CHAT_KEY, false);
        let admitted = self
            .harness_for_chat(DRAFT_CHAT_KEY)
            .map_or(&[][..], |h| &h.access_modes);
        let default = self
            .default_access_of(&self.selection_for_chat(DRAFT_CHAT_KEY))
            .unwrap_or_else(|| resolve_harness_access_mode(admitted, None, false));
        if let Some(sel) = self.chat_selections.get_mut(DRAFT_CHAT_KEY) {
            sel.access_before_plan = None;
            if access_rank(chosen) > access_rank(default) {
                sel.access_mode = Some(default);
            }
        }
    }

    pub(super) fn carry_access_step_down(&mut self, from: &str, to: &str) {
        if let Some(step) = self.access_memory.step_downs.remove(from) {
            self.access_memory.step_downs.insert(to.to_owned(), step);
        }
        self.access_memory.unpicked.remove(to);
        if let Some(mode) = self.access_memory.unpicked.remove(from) {
            self.access_memory.unpicked.insert(to.to_owned(), mode);
        }
    }

    pub fn is_access_stepped_down(&self, chat_key: &str, plan_mode: bool, notice: &str) -> bool {
        self.access_memory
            .step_downs
            .get(chat_key)
            .is_some_and(|step| {
                step.notice == notice
                    && self.effective_access_mode_for(chat_key, plan_mode) == step.used
            })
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
        &mut self,
        chat_key: &str,
        harness_id: Option<&str>,
        mode: SessionAccessMode,
        before: Option<SessionAccessMode>,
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
        let host_id = self.host_id_for_chat(chat_key);
        if host_id.is_remote() {
            let change = AccessChange {
                host_id,
                project_id,
                binding_id,
                mode,
                before,
            };
            return self.save_remote_access(chat_key, change, cx);
        }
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
                    s.push_toast(format!("Could not save access mode: {err}"), true);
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
        self.access_memory.step_downs.remove(chat_key);
        self.access_memory.unpicked.remove(chat_key);
        let host_id = self.host_id_for_chat(chat_key);
        let mode = mode.map(|m| self.clamp_access_mode_for_host(host_id, m));
        let mut sel = self.selection_for_chat(chat_key);
        let harness_id = sel.harness_id.clone();
        let before = sel.access_mode;
        let current = self.effective_access_mode_for(chat_key, false);
        if mode != Some(SessionAccessMode::Plan) {
            sel.access_before_plan = None;
        } else if current != SessionAccessMode::Plan {
            sel.access_before_plan = Some(current);
        }
        sel.access_mode = mode;
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_access_mode = mode;
        }
        if chat_key == NEW_THREAD_KEY
            && let Some(own) = &mut self.new_thread.own_agent
        {
            own.selection.access_mode = mode;
            own.selection.access_before_plan = sel.access_before_plan;
            own.is_access_unpicked = false;
        }
        self.insert_chat_selection(chat_key.to_owned(), sel);
        if let Some(next_mode) = mode {
            self.push_live_chat_access_mode(chat_key, harness_id.as_deref(), next_mode, before, cx);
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
    if ran_as == M::Plan && sage_acp_core::plans_in_read_only(binding) {
        return M::Plan;
    }
    if fits(current, ran_as) {
        return current;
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
            self.access_memory
                .repeated_turns
                .insert(chat_id.to_owned(), ran_as);
        }
        send(self);
        self.access_memory.repeated_turns.remove(chat_id);
    }

    pub(super) fn no_wider_than_repeated_turn(
        &self,
        chat_key: &str,
        current: SessionAccessMode,
    ) -> SessionAccessMode {
        let Some(ran_as) = self.access_memory.repeated_turns.get(chat_key) else {
            return current;
        };
        let harness = self.harness_for_chat(chat_key);
        let binding = harness.and_then(|h| h.binding_id.as_deref()).unwrap_or("");
        let admitted = harness.map_or(&[][..], |h| h.access_modes.as_slice());
        repeated_access_mode(binding, admitted, *ran_as, current)
    }
}

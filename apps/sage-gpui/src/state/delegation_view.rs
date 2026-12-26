//! Per-parent Sage-run delegation view cache, async off-thread loading (`D1`/`L1`),
//! F1 spawn approval actions, identity resolution helpers, and transient "Open as chat" (`O1`).

use gpui::Context;
use sage_acp_service::SubthreadView;
use sage_domain::harness::ModelOption;
use sage_ui_model::{
    HarnessCatalogEntry, SageRunIdentityInput, SubagentIdentity, SubagentUiState,
    resolve_native_identity, resolve_sagerun_identity,
};

use crate::state::{
    ChatScrollMemory, ReferencedThreadReturn, SAGERUN_PAGE_TURNS, SavedChatScroll,
    SubagentTranscriptView, WorkbenchState,
};

impl WorkbenchState {
    /// Returns the subagent breadcrumb stack belonging to `chat_id` (empty if none or another chat).
    pub fn subagent_stack_for_chat(&self, chat_id: &str) -> &[SubagentTranscriptView] {
        if self
            .subagent_stack
            .first()
            .is_some_and(|root| root.parent_chat_id == chat_id)
        {
            &self.subagent_stack
        } else {
            &[]
        }
    }

    /// Returns cached Sage-run subthreads owned by `parent_chat_id` (bounded at 64).
    pub fn delegated_subthreads_for(&self, parent_chat_id: &str) -> &[SubthreadView] {
        self.right_pane_subagents.delegated.get(parent_chat_id)
    }

    /// Finds a cached Sage-run subthread by `(parent_chat_id, child_chat_id)`.
    pub fn find_delegated_subthread(
        &self,
        parent_chat_id: &str,
        child_chat_id: &str,
    ) -> Option<&SubthreadView> {
        self.right_pane_subagents
            .delegated
            .find_child(parent_chat_id, child_chat_id)
    }

    /// Returns `true` when `chat_id` is a transient delegated child opened via "Open as chat".
    pub fn is_transient_delegated_child(&self, chat_id: &str) -> bool {
        self.return_thread
            .as_ref()
            .is_some_and(|r| r.target_chat_id == chat_id)
    }

    /// Applies fetched `SubthreadView` rows to the bounded LRU cache and syncs live status
    /// onto any open subagent transcript frames.
    fn apply_delegated_subthreads(&mut self, parent_chat_id: &str, rows: Vec<SubthreadView>) {
        let identities: Vec<(
            String,
            SubagentIdentity,
            SubagentUiState,
            Option<String>,
            bool,
        )> = rows
            .iter()
            .map(|row| {
                (
                    row.subthread_id.clone(),
                    self.resolve_sagerun_subagent_identity(row),
                    SubagentUiState::from_sagerun(
                        row.state.as_str(),
                        row.wait_reason.map(|w| w.as_str()),
                    ),
                    row.state_reason.clone(),
                    row.stalled,
                )
            })
            .collect();
        for (cid, identity, ui_state, state_reason, stalled) in identities {
            for frame in self.subagent_stack.iter_mut() {
                if frame.parent_chat_id == parent_chat_id && frame.child_thread_id == cid {
                    frame.identity = identity.clone();
                    frame.ui_state = ui_state;
                    frame.state_reason = state_reason.clone();
                    frame.stalled = stalled;
                }
            }
            for (_, frame) in self.right_pane_subagents.tabs.iter_mut() {
                if frame.parent_chat_id == parent_chat_id && frame.child_thread_id == cid {
                    frame.identity = identity.clone();
                    frame.ui_state = ui_state;
                    frame.state_reason = state_reason.clone();
                    frame.stalled = stalled;
                }
            }
        }
        self.right_pane_subagents
            .delegated
            .set(parent_chat_id.to_owned(), rows);
    }

    /// Synchronously refreshes delegated subthreads for `(project_id, parent_chat_id)`
    /// (local-only / contract tests; remote UI paths use `refresh_delegated_subthreads_async`).
    pub fn refresh_delegated_subthreads(&mut self, project_id: &str, parent_chat_id: &str) {
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            return;
        }
        let rows =
            self.runtime
                .list_delegated_subthreads_for_host(host_id, project_id, parent_chat_id);
        self.apply_delegated_subthreads(parent_chat_id, rows);
    }

    /// Refreshes delegated subthreads for `(project_id, parent_chat_id)` off the UI thread
    /// with per-parent in-flight/dirty/generation coalescing (`D1`, `L1`).
    pub fn refresh_delegated_subthreads_async(
        &mut self,
        project_id: String,
        parent_chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(req_gen) = self
            .right_pane_subagents
            .delegated
            .begin_load(&parent_chat_id)
        else {
            return;
        };
        let rt = self.runtime.clone();
        let host_id = self.active_host_id();
        let pid = project_id.clone();
        let cid = parent_chat_id.clone();
        cx.spawn(async move |this, cx| {
            let fetch_pid = pid.clone();
            let fetch_cid = cid.clone();
            let rows = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        rt.list_delegated_subthreads_for_host(host_id, &fetch_pid, &fetch_cid)
                    })
                    .await
            } else {
                rt.list_delegated_subthreads_on_host(host_id, &fetch_pid, &fetch_cid)
                    .await
            };
            let _ = this.update(cx, |state, cx| {
                let (is_latest, follow_up) = state
                    .right_pane_subagents
                    .delegated
                    .finish_load(&cid, req_gen);
                if is_latest && state.active_host_id() == host_id {
                    state.apply_delegated_subthreads(&cid, rows);
                    state.projection_revision = state.projection_revision.wrapping_add(1);
                    cx.notify();
                }
                if follow_up {
                    state.refresh_delegated_subthreads_async(pid, cid, cx);
                }
            });
        })
        .detach();
    }

    /// Refreshes delegated subthreads for all currently visible center chat panes (sync).
    pub fn refresh_visible_delegated_subthreads(&mut self) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        for chat_id in self.visible_chat_ids() {
            self.refresh_delegated_subthreads(&project_id, &chat_id);
        }
    }

    /// Refreshes delegated subthreads for all currently visible center chat panes off-thread (`D1`).
    pub fn refresh_visible_delegated_subthreads_async(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        for chat_id in self.visible_chat_ids() {
            self.refresh_delegated_subthreads_async(project_id.clone(), chat_id, cx);
        }
    }

    /// Ensures `parent_chat_id`'s delegated subthreads are loaded (triggers off-thread fetch on miss).
    pub fn ensure_delegated_subthreads_loaded(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.right_pane_subagents.delegated.contains(parent_chat_id) {
            self.refresh_delegated_subthreads_async(
                project_id.to_owned(),
                parent_chat_id.to_owned(),
                cx,
            );
        }
    }

    /// Expands the chunked turn window for a Sage-run subagent transcript frame (`V1`).
    pub fn load_earlier_sagerun_turns(
        &mut self,
        child_thread_id: &str,
        right_pane_id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let target = if let Some(tid) = right_pane_id {
            self.right_pane_subagents
                .tabs
                .iter_mut()
                .find(|(id, _)| *id == tid)
                .map(|(_, v)| v)
        } else {
            self.subagent_stack
                .iter_mut()
                .find(|v| v.child_thread_id == child_thread_id)
        };
        if let Some(view) = target {
            view.sagerun_visible_turns = view
                .sagerun_visible_turns
                .max(SAGERUN_PAGE_TURNS)
                .saturating_add(SAGERUN_PAGE_TURNS);
            cx.notify();
        }
    }

    fn resolve_parent_project_id(&self, parent_chat_id: &str) -> Option<String> {
        self.chat_pages
            .get(parent_chat_id)
            .map(|c| c.view.project_id.as_str().to_owned())
            .or_else(|| self.active_project.as_ref().map(|p| p.id.clone()))
    }

    /// F1: approves a queued `spawnApproval` child (optionally allowing future non-write
    /// spawns in the same chat).
    pub fn approve_delegated_spawn(
        &mut self,
        parent_chat_id: &str,
        child_chat_id: &str,
        allow_for_chat: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.resolve_parent_project_id(parent_chat_id) else {
            return;
        };
        self.runtime.approve_subthread_for_host(
            self.host_id_for_chat(parent_chat_id),
            project_id,
            parent_chat_id.to_owned(),
            child_chat_id.to_owned(),
            allow_for_chat,
        );
        cx.notify();
    }

    /// F1: declines a queued `spawnApproval` child (`cancelled` / `spawnDeclined`).
    pub fn decline_delegated_spawn(
        &mut self,
        parent_chat_id: &str,
        child_chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.resolve_parent_project_id(parent_chat_id) else {
            return;
        };
        self.runtime.decline_subthread_for_host(
            self.host_id_for_chat(parent_chat_id),
            project_id,
            parent_chat_id.to_owned(),
            child_chat_id.to_owned(),
        );
        cx.notify();
    }

    /// Cancels a non-settled Sage-run child subthread off the UI thread.
    pub fn cancel_delegated_subthread(
        &mut self,
        parent_chat_id: &str,
        child_chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.resolve_parent_project_id(parent_chat_id) else {
            return;
        };
        self.runtime.cancel_subthread_for_host(
            self.host_id_for_chat(parent_chat_id),
            project_id,
            parent_chat_id.to_owned(),
            child_chat_id.to_owned(),
        );
        cx.notify();
    }

    /// Builds a pure `HarnessCatalogEntry` view over `self.harnesses` and cached model catalogs.
    fn with_harness_catalog<R>(&self, f: impl FnOnce(&[HarnessCatalogEntry<'_>]) -> R) -> R {
        static EMPTY_MODELS: &[ModelOption] = &[];
        let entries: Vec<HarnessCatalogEntry<'_>> = self
            .harnesses
            .iter()
            .map(|h| {
                let models = self
                    .harness_models_cache
                    .iter()
                    .find(|(id, _)| id == &h.id)
                    .map_or(EMPTY_MODELS, |(_, list)| list.as_slice());
                HarnessCatalogEntry {
                    harness_id: h.id.as_str(),
                    binding_id: h.binding_id.as_deref(),
                    brand: h.brand,
                    display_name: h.name.as_str(),
                    models,
                }
            })
            .collect();
        f(&entries)
    }

    /// Resolves a native subagent's identity from the **turn's actual session binding**
    /// (never the composer's selected harness) and reported model/effort.
    pub fn resolve_native_subagent_identity(
        &self,
        parent_chat_id: Option<&str>,
        turn_session_id: Option<&str>,
        fallback_binding: Option<&str>,
        reported_model: Option<&str>,
        reported_effort: Option<&str>,
    ) -> SubagentIdentity {
        let session_binding = parent_chat_id
            .and_then(|cid| self.chat_pages.get(cid))
            .and_then(|loaded| {
                let sessions = loaded.page.sessions.as_slice();
                if let Some(sid) = turn_session_id {
                    sessions
                        .iter()
                        .find(|s| s.id.as_str() == sid)
                        .map(|s| s.binding_id.as_str())
                } else {
                    loaded
                        .page
                        .current_session_id
                        .as_ref()
                        .and_then(|sid| sessions.iter().find(|s| &s.id == sid))
                        .or_else(|| sessions.last())
                        .map(|s| s.binding_id.as_str())
                }
            })
            .or(fallback_binding);
        self.with_harness_catalog(|catalog| {
            resolve_native_identity(session_binding, reported_model, reported_effort, catalog)
        })
    }

    /// Resolves a Sage-run cross-harness child's identity from its persisted `SubthreadView`.
    pub fn resolve_sagerun_subagent_identity(&self, view: &SubthreadView) -> SubagentIdentity {
        self.with_harness_catalog(|catalog| {
            resolve_sagerun_identity(
                SageRunIdentityInput {
                    harness_id: view.identity.harness_id.as_deref(),
                    brand: view.identity.brand,
                    model_id: view.identity.model_id.as_deref(),
                    model_display_name: view.identity.model_display_name.as_deref(),
                    effort: view.identity.effort.as_deref(),
                    identity_source: view.identity.identity_source.as_str(),
                },
                catalog,
            )
        })
    }

    /// Opens a Sage-run child subthread as a transient center chat pane anchored to its parent
    /// without auto-splitting and without writing the child id into the persisted split (`O1`).
    pub fn open_sagerun_subthread_as_chat(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        child_chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let parent_title = self.chat_pages.get(parent_chat_id).map_or_else(
            || "parent chat".to_owned(),
            |chat| crate::shell::display_chat_title(chat.page.title.as_str()),
        );
        self.return_thread = Some(ReferencedThreadReturn {
            project_id: project_id.to_owned(),
            chat_id: parent_chat_id.to_owned(),
            target_chat_id: child_chat_id.to_owned(),
            title: parent_title,
        });
        self.subagent_stack.clear();
        if let Some(split) = &mut self.split_chats {
            if self.active_chat_id.as_deref() == Some(split.secondary_chat_id.as_str()) {
                split.secondary_chat_id = child_chat_id.to_owned();
            } else {
                split.primary_chat_id = child_chat_id.to_owned();
            }
        }
        self.active_chat_id = Some(child_chat_id.to_owned());
        self.reload_chat_page(project_id, child_chat_id, cx);
        self.sync_active_selection_fields();
        cx.notify();
    }

    /// Pops one level from `subagent_stack`, restoring parent chat scroll when returning to depth 0.
    pub fn pop_subagent_transcript(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(popped) = self.subagent_stack.pop() else {
            return false;
        };
        if self.subagent_stack.is_empty()
            && let Some(scroll_y) = popped.saved_parent_scroll_y
        {
            ChatScrollMemory::queue_restore(
                popped.parent_chat_id,
                SavedChatScroll {
                    scroll_y,
                    following: popped.saved_parent_following,
                },
                cx,
            );
        }
        cx.notify();
        true
    }

    /// Truncates `subagent_stack` to `keep_len` (`0` returns to the parent chat with scroll restored).
    pub fn truncate_subagent_stack(&mut self, keep_len: usize, cx: &mut Context<Self>) {
        if keep_len >= self.subagent_stack.len() {
            return;
        }
        if keep_len == 0 {
            if let Some(root) = self.subagent_stack.first().cloned()
                && let Some(scroll_y) = root.saved_parent_scroll_y
            {
                ChatScrollMemory::queue_restore(
                    root.parent_chat_id,
                    SavedChatScroll {
                        scroll_y,
                        following: root.saved_parent_following,
                    },
                    cx,
                );
            }
            self.subagent_stack.clear();
        } else {
            self.subagent_stack.truncate(keep_len);
        }
        cx.notify();
    }
}

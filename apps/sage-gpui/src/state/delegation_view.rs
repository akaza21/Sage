//! Per-parent Sage-run delegation view cache, identity resolution helpers, cancel dispatch,
//! and "Open as chat" action (honoring max 2 center panes / never auto-split).

use gpui::Context;
use sage_acp_service::SubthreadView;
use sage_domain::harness::ModelOption;
use sage_ui_model::{
    HarnessCatalogEntry, SageRunIdentityInput, SubagentIdentity, SubagentUiState,
    resolve_native_identity, resolve_sagerun_identity,
};

use crate::state::{ReferencedThreadReturn, WorkbenchState};

impl WorkbenchState {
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

    /// Refreshes the bounded Sage-run subthreads list for `(project_id, parent_chat_id)`
    /// from Rust/SQLite and syncs live status onto any open subagent transcript frames.
    pub fn refresh_delegated_subthreads(&mut self, project_id: &str, parent_chat_id: &str) {
        let rows = self
            .runtime
            .list_delegated_subthreads(project_id, parent_chat_id);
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

    /// Refreshes delegated subthreads for all currently visible center chat panes.
    pub fn refresh_visible_delegated_subthreads(&mut self) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        for chat_id in self.visible_chat_ids() {
            self.refresh_delegated_subthreads(&project_id, &chat_id);
        }
    }

    /// Cancels a non-settled Sage-run child subthread off the UI thread.
    pub fn cancel_delegated_subthread(
        &mut self,
        parent_chat_id: &str,
        child_chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let project_id = self
            .chat_pages
            .get(parent_chat_id)
            .map(|c| c.view.project_id.as_str().to_owned())
            .or_else(|| self.active_project.as_ref().map(|p| p.id.clone()));
        let Some(project_id) = project_id else {
            return;
        };
        self.runtime.cancel_delegated_subthread_async(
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

    /// Opens a Sage-run child subthread as a normal center chat pane without auto-splitting
    /// (strictly honoring AGENTS.md max 2 center panes / never auto-split) and installs a
    /// return pill back to its parent chat.
    pub fn open_sagerun_subthread_as_chat(
        &mut self,
        project_id: &str,
        parent_chat_id: &str,
        child_chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let parent_title = self
            .chat_pages
            .get(parent_chat_id)
            .map(|c| c.page.title.as_str().to_owned())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Parent chat".to_owned());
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
}

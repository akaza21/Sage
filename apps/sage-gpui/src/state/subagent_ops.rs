//! Subagent transcript breadcrumb stack navigation, child-transcript loading (`F2`),
//! and live `ProjectionChanged` frame refresh (`PR-16b` R6).

#[path = "delegation_view.rs"]
mod delegation_view;

use std::sync::Arc;

use gpui::Context;
use sage_acp_protocol::contract::RuntimeEpoch;
use sage_acp_service::ChildTranscriptRead;
use sage_ui_model::{ChatViewModelCache, SubagentIdentity, SubagentOrigin, SubagentUiState};

use super::{
    ChatScrollMemory, MAX_SUBAGENT_DEPTH, SAGERUN_PAGE_TURNS, SavedChatScroll,
    SubagentTranscriptView, WorkbenchState,
};

/// Parameters for opening a read-only subagent child transcript view (`F2`, `PR-16b`).
#[derive(Debug, Clone)]
pub struct SubagentTranscriptRequest {
    pub parent_chat_id: String,
    pub item_id: String,
    pub child_thread_id: String,
    pub role_label: String,
    pub identity: SubagentIdentity,
    pub ui_state: SubagentUiState,
    pub state_reason: Option<String>,
    pub stalled: bool,
}

/// Backend coordinates for one async child-transcript read.
pub(super) enum ChildLoad {
    Native {
        project_id: String,
        chat_id: String,
        session_id: String,
        epoch: RuntimeEpoch,
        item_id: String,
        child_thread_id: String,
    },
    SageRun {
        project_id: String,
        child_chat_id: String,
    },
}

/// Where a loaded child transcript lands: the center breadcrumb stack or a right-pane tab.
pub(super) enum SubagentFrameSlot {
    Stack(String),
    RightPane(u64),
}

impl WorkbenchState {
    /// Opens a read-only subagent child transcript in the center pane's breadcrumb stack (`F2`).
    /// Pushes onto `subagent_stack` when already inside the same parent chat (nested subagents).
    pub fn open_subagent_transcript(
        &mut self,
        req: SubagentTranscriptRequest,
        cx: &mut Context<Self>,
    ) {
        let same_parent_stack = self
            .subagent_stack
            .first()
            .is_some_and(|root| root.parent_chat_id == req.parent_chat_id);
        if same_parent_stack {
            if let Some(existing_idx) = self
                .subagent_stack
                .iter()
                .position(|v| v.child_thread_id == req.child_thread_id)
            {
                self.subagent_stack.truncate(existing_idx + 1);
                cx.notify();
                return;
            }
            if self.subagent_stack.len() >= MAX_SUBAGENT_DEPTH {
                self.push_toast("Maximum nested subagent depth reached.", true);
                cx.notify();
                return;
            }
        }
        let saved_scroll = if same_parent_stack {
            None
        } else {
            ChatScrollMemory::last_for_chat(&req.parent_chat_id, cx)
        };
        let slot = SubagentFrameSlot::Stack(req.child_thread_id.clone());
        let (frame, load) = self.build_subagent_frame(req, saved_scroll);
        if same_parent_stack {
            self.subagent_stack.push(frame);
        } else {
            self.subagent_stack = vec![frame];
        }
        cx.notify();
        if let Some(load) = load {
            self.spawn_child_transcript_load(load, slot, cx);
        }
    }

    fn resolve_child_load(
        &self,
        origin: SubagentOrigin,
        parent_chat_id: &str,
        item_id: &str,
        child_thread_id: &str,
        project_hint: Option<&str>,
    ) -> (Option<String>, Option<ChildLoad>) {
        let project_id = project_hint
            .map(str::to_owned)
            .or_else(|| {
                self.chat_pages
                    .get(parent_chat_id)
                    .map(|c| c.view.project_id.as_str().to_owned())
            })
            .or_else(|| self.active_project.as_ref().map(|p| p.id.clone()));
        if origin == SubagentOrigin::SageRun {
            let load = project_id.clone().map(|pid| ChildLoad::SageRun {
                project_id: pid,
                child_chat_id: child_thread_id.to_owned(),
            });
            return (project_id, load);
        }
        let lookup = self.chat_pages.get(parent_chat_id).and_then(|loaded| {
            if let Some(found) = loaded.page.turns.as_slice().iter().find_map(|t| {
                t.items
                    .as_slice()
                    .iter()
                    .find(|it| it.id.as_str() == item_id)
            }) {
                return Some((
                    found.project_id.as_str().to_owned(),
                    found.session_id.as_str().to_owned(),
                    found.runtime_epoch,
                ));
            }
            let sid = loaded.page.current_session_id.as_ref()?;
            let session = loaded
                .page
                .sessions
                .as_slice()
                .iter()
                .find(|s| &s.id == sid)?;
            let epoch = session.runtime_epoch?;
            Some((
                loaded.view.project_id.as_str().to_owned(),
                sid.as_str().to_owned(),
                epoch,
            ))
        });
        let pid = lookup.as_ref().map(|l| l.0.clone()).or(project_id);
        let load = lookup.map(|(pid, session_id, epoch)| ChildLoad::Native {
            project_id: pid,
            chat_id: parent_chat_id.to_owned(),
            session_id,
            epoch,
            item_id: item_id.to_owned(),
            child_thread_id: child_thread_id.to_owned(),
        });
        (pid, load)
    }

    /// Builds a loading subagent frame directly from `req.identity` (zero parent-binding inference).
    pub(super) fn build_subagent_frame(
        &self,
        req: SubagentTranscriptRequest,
        saved_scroll: Option<SavedChatScroll>,
    ) -> (SubagentTranscriptView, Option<ChildLoad>) {
        let (project_id, load) = self.resolve_child_load(
            req.identity.origin,
            &req.parent_chat_id,
            &req.item_id,
            &req.child_thread_id,
            None,
        );
        let frame = SubagentTranscriptView {
            project_id,
            parent_chat_id: req.parent_chat_id,
            item_id: req.item_id,
            child_thread_id: req.child_thread_id,
            role_label: req.role_label,
            identity: req.identity,
            ui_state: req.ui_state,
            state_reason: req.state_reason,
            stalled: req.stalled,
            saved_parent_scroll_y: saved_scroll.map(|s| s.scroll_y),
            saved_parent_following: saved_scroll.is_none_or(|s| s.following),
            loading: load.is_some(),
            load_in_flight: false,
            load_dirty: false,
            load_gen: 0,
            error: load
                .is_none()
                .then(|| "No active or stored subagent transcript for this session.".to_owned()),
            snapshot: None,
            sagerun_page: None,
            sagerun_vm: None,
            sagerun_visible_turns: SAGERUN_PAGE_TURNS,
            snapshot_rev: 0,
        };
        (frame, load)
    }

    fn subagent_frame_mut(
        &mut self,
        slot: &SubagentFrameSlot,
    ) -> Option<&mut SubagentTranscriptView> {
        match slot {
            SubagentFrameSlot::Stack(child) => self
                .subagent_stack
                .iter_mut()
                .find(|v| &v.child_thread_id == child),
            SubagentFrameSlot::RightPane(id) => self
                .right_pane_subagents
                .tabs
                .iter_mut()
                .find(|(tid, _)| tid == id)
                .map(|(_, v)| v),
        }
    }

    /// Re-reads any open subagent frames (breadcrumb stack or right-pane tabs) affected by
    /// a `ProjectionChanged` event (`PR-16b` R6 live updates).
    pub(super) fn refresh_open_subagent_frames_for_projection(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let mut to_reload: Vec<(ChildLoad, SubagentFrameSlot)> = Vec::new();
        let stack_slots = self
            .subagent_stack
            .iter()
            .map(|f| (SubagentFrameSlot::Stack(f.child_thread_id.clone()), f));
        let tab_slots = self
            .right_pane_subagents
            .tabs
            .iter()
            .map(|(id, f)| (SubagentFrameSlot::RightPane(*id), f));
        for (slot, frame) in stack_slots.chain(tab_slots) {
            let matches = match frame.identity.origin {
                SubagentOrigin::Native => frame.parent_chat_id == chat_id,
                SubagentOrigin::SageRun => frame.child_thread_id == chat_id,
            };
            if matches
                && let (_, Some(load)) = self.resolve_child_load(
                    frame.identity.origin,
                    &frame.parent_chat_id,
                    &frame.item_id,
                    &frame.child_thread_id,
                    Some(project_id),
                )
            {
                to_reload.push((load, slot));
            }
        }
        for (load, slot) in to_reload {
            self.spawn_child_transcript_load(load, slot, cx);
        }
    }

    /// Reads the child transcript off-thread with one-in-flight coalescing (`R1`),
    /// revision gating, and off-thread `ChatViewModel` build for Sage-run pages (`V1`).
    pub(super) fn spawn_child_transcript_load(
        &mut self,
        load: ChildLoad,
        slot: SubagentFrameSlot,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.subagent_frame_mut(&slot) else {
            return;
        };
        if view.load_in_flight {
            view.load_dirty = true;
            return;
        }
        view.load_in_flight = true;
        view.load_dirty = false;
        view.load_gen = view.load_gen.wrapping_add(1);
        let req_gen = view.load_gen;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| match load {
            ChildLoad::Native {
                project_id,
                chat_id,
                session_id,
                epoch,
                item_id,
                child_thread_id,
            } => {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        rt.read_child_transcript(&crate::runtime::ChildTranscriptRequest {
                            project_id: &project_id,
                            chat_id: &chat_id,
                            session_id: &session_id,
                            runtime_epoch: epoch,
                            item_id: &item_id,
                            child_thread_id: &child_thread_id,
                        })
                    })
                    .await;
                let _ = this.update(cx, |state, cx| {
                    let follow_up = {
                        let Some(view) = state.subagent_frame_mut(&slot) else {
                            return;
                        };
                        if view.load_gen != req_gen {
                            return;
                        }
                        view.load_in_flight = false;
                        view.loading = false;
                        match result {
                            Ok(
                                ChildTranscriptRead::Current(s)
                                | ChildTranscriptRead::FromEarlierSession(s),
                            ) => {
                                view.snapshot = Some(s);
                                view.snapshot_rev = view.snapshot_rev.wrapping_add(1);
                                view.error = None;
                            }
                            Ok(ChildTranscriptRead::TooLarge) => {
                                view.error = Some(
                                    "Subagent transcript exceeded Sage's bounded retention cap."
                                        .into(),
                                );
                            }
                            Err(err) => {
                                view.error =
                                    Some(format!("Subagent transcript unavailable: {err}"));
                            }
                        }
                        let dirty = std::mem::take(&mut view.load_dirty);
                        dirty.then(|| {
                            (
                                view.identity.origin,
                                view.parent_chat_id.clone(),
                                view.item_id.clone(),
                                view.child_thread_id.clone(),
                                view.project_id.clone(),
                            )
                        })
                    };
                    cx.notify();
                    state.maybe_reload_dirty_subagent_frame(follow_up, slot, cx);
                });
            }
            ChildLoad::SageRun {
                project_id,
                child_chat_id,
            } => {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        rt.load_chat_page(&project_id, &child_chat_id).map(|page| {
                            let mut cache = ChatViewModelCache::new();
                            let vm = Arc::new(cache.apply_page(&page).clone());
                            (Arc::new(page), vm)
                        })
                    })
                    .await;
                let _ = this.update(cx, |state, cx| {
                    let follow_up = {
                        let Some(view) = state.subagent_frame_mut(&slot) else {
                            return;
                        };
                        if view.load_gen != req_gen {
                            return;
                        }
                        view.load_in_flight = false;
                        view.loading = false;
                        match result {
                            Ok((page, vm)) => {
                                view.sagerun_page = Some(page);
                                view.sagerun_vm = Some(vm);
                                view.snapshot_rev = view.snapshot_rev.wrapping_add(1);
                                view.error = None;
                            }
                            Err(err) => {
                                view.error = Some(format!("Subagent chat page unavailable: {err}"));
                            }
                        }
                        let dirty = std::mem::take(&mut view.load_dirty);
                        dirty.then(|| {
                            (
                                view.identity.origin,
                                view.parent_chat_id.clone(),
                                view.item_id.clone(),
                                view.child_thread_id.clone(),
                                view.project_id.clone(),
                            )
                        })
                    };
                    cx.notify();
                    state.maybe_reload_dirty_subagent_frame(follow_up, slot, cx);
                });
            }
        })
        .detach();
    }

    fn maybe_reload_dirty_subagent_frame(
        &mut self,
        follow_up: Option<(SubagentOrigin, String, String, String, Option<String>)>,
        slot: SubagentFrameSlot,
        cx: &mut Context<Self>,
    ) {
        if let Some((orig, pid, iid, cid, proj)) = follow_up
            && let (_, Some(next_load)) =
                self.resolve_child_load(orig, &pid, &iid, &cid, proj.as_deref())
        {
            self.spawn_child_transcript_load(next_load, slot, cx);
        }
    }
}

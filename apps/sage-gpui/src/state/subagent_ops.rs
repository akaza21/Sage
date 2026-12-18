//! Subagent transcript breadcrumb stack navigation and child-transcript loading (`F2`).

use gpui::Context;
use sage_acp_protocol::contract::RuntimeEpoch;
use sage_acp_service::ChildTranscriptRead;
use sage_domain::harness::HarnessBrand;

use super::{
    ChatScrollMemory, MAX_SUBAGENT_DEPTH, SavedChatScroll, SubagentTranscriptView, WorkbenchState,
    resolve_harness_id_for_binding,
};

/// Parameters for opening a read-only subagent child transcript view (`F2`).
#[derive(Debug, Clone)]
pub struct SubagentTranscriptRequest {
    pub parent_chat_id: String,
    pub item_id: String,
    pub child_thread_id: String,
    pub role_label: String,
    pub harness_id: Option<String>,
    pub brand: Option<HarnessBrand>,
}

/// Backend coordinates for one async child-transcript read.
pub(super) struct ChildLoad {
    project_id: String,
    chat_id: String,
    session_id: String,
    epoch: RuntimeEpoch,
    item_id: String,
    child_thread_id: String,
}

/// Where a loaded child transcript lands: the center breadcrumb stack or a right-pane tab.
pub(super) enum SubagentFrameSlot {
    Stack(String),
    RightPane(u64),
}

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

    /// Builds a loading subagent frame plus the backend lookup needed to fetch its transcript.
    pub(super) fn build_subagent_frame(
        &self,
        req: SubagentTranscriptRequest,
        saved_scroll: Option<SavedChatScroll>,
    ) -> (SubagentTranscriptView, Option<ChildLoad>) {
        let SubagentTranscriptRequest {
            parent_chat_id,
            item_id,
            child_thread_id,
            role_label,
            harness_id,
            brand,
        } = req;
        let lookup: Option<(String, String, RuntimeEpoch, Option<String>)> =
            self.chat_pages.get(&parent_chat_id).and_then(|loaded| {
                let binding_for_session = |sid: &str| {
                    loaded
                        .page
                        .sessions
                        .as_slice()
                        .iter()
                        .find(|s| s.id.as_str() == sid)
                        .and_then(|s| {
                            resolve_harness_id_for_binding(&self.harnesses, s.binding_id.as_str())
                        })
                };
                if let Some(found) = loaded.page.turns.as_slice().iter().find_map(|t| {
                    t.items
                        .as_slice()
                        .iter()
                        .find(|it| it.id.as_str() == item_id)
                }) {
                    let hid = binding_for_session(found.session_id.as_str());
                    return Some((
                        found.project_id.as_str().to_owned(),
                        found.session_id.as_str().to_owned(),
                        found.runtime_epoch,
                        hid,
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
                let hid =
                    resolve_harness_id_for_binding(&self.harnesses, session.binding_id.as_str());
                Some((
                    loaded.view.project_id.as_str().to_owned(),
                    sid.as_str().to_owned(),
                    epoch,
                    hid,
                ))
            });

        let resolved_harness_id = harness_id.or_else(|| lookup.as_ref().and_then(|l| l.3.clone()));
        let resolved_brand = resolved_harness_id
            .as_deref()
            .and_then(|hid| {
                self.harnesses
                    .iter()
                    .find(|h| h.id == hid)
                    .and_then(|h| h.brand)
            })
            .or(brand);
        let frame = SubagentTranscriptView {
            parent_chat_id: parent_chat_id.clone(),
            child_thread_id: child_thread_id.clone(),
            role_label,
            harness_id: resolved_harness_id,
            brand: resolved_brand,
            saved_parent_scroll_y: saved_scroll.map(|s| s.scroll_y),
            saved_parent_following: saved_scroll.is_none_or(|s| s.following),
            loading: lookup.is_some(),
            error: lookup
                .is_none()
                .then(|| "No active or stored subagent transcript for this session.".to_owned()),
            snapshot: None,
            snapshot_rev: 0,
        };
        let load = lookup.map(|(project_id, session_id, epoch, _)| ChildLoad {
            project_id,
            chat_id: parent_chat_id,
            session_id,
            epoch,
            item_id,
            child_thread_id,
        });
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

    /// Reads the child transcript off-thread and applies it to the frame at `slot` (if still open).
    pub(super) fn spawn_child_transcript_load(
        &self,
        load: ChildLoad,
        slot: SubagentFrameSlot,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    rt.read_child_transcript(&crate::runtime::ChildTranscriptRequest {
                        project_id: &load.project_id,
                        chat_id: &load.chat_id,
                        session_id: &load.session_id,
                        runtime_epoch: load.epoch,
                        item_id: &load.item_id,
                        child_thread_id: &load.child_thread_id,
                    })
                })
                .await;
            let _ = this.update(cx, |state, cx| {
                let Some(view) = state.subagent_frame_mut(&slot) else {
                    return;
                };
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
                            "Subagent transcript exceeded Sage's bounded retention cap.".into(),
                        );
                    }
                    Err(err) => {
                        view.error = Some(format!("Subagent transcript unavailable: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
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

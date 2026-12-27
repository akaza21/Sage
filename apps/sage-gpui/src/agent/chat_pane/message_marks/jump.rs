use gpui::{Action, AppContext as _, Context};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::AcpChatPage;
use sage_host_protocol::id::HostId;
use sage_ui_model::{ChatViewModel, project_chat_page};

use super::ChatPane;
use crate::agent::chat_pane::earlier_turns::EarlierTurnsState;
use crate::mermaid::JumpAnchorSlot;
use crate::runtime::BackendRuntime;

#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = sage_workbench, no_json)]
pub(crate) enum GoToMessage {
    Previous,
    Next,
    Newest,
}

pub(in crate::agent::chat_pane) fn load_page(
    runtime: &BackendRuntime,
    host_id: HostId,
    project: SageProjectId,
    chat: SageChatId,
    cursor: PageCursor,
) -> Option<(AcpChatPage, ChatViewModel)> {
    let page = runtime
        .load_chat_page_with_cursor_for_host(host_id, project.as_str(), chat.as_str(), Some(cursor))
        .ok()?;
    let view = project_chat_page(&page);
    Some((page, view))
}

impl ChatPane {
    pub(crate) fn go_to(&mut self, to: GoToMessage, cx: &mut Context<Self>) {
        let marks = self.message_marks.read(cx);
        let ix = match to {
            GoToMessage::Previous => marks.previous(),
            GoToMessage::Next => marks.next(),
            GoToMessage::Newest => None,
        };
        match ix {
            Some(ix) => self.go_to_message(ix, cx),
            None if to == GoToMessage::Previous => {}
            None if marks.is_subagent() => {
                marks.scroll.scroll_to_bottom();
                cx.notify();
            }
            None => self.jump_to_latest_turns(cx),
        }
    }

    pub(super) fn go_to_message(&mut self, ix: usize, cx: &mut Context<Self>) {
        let is_subagent = self.message_marks.update(cx, |marks, cx| {
            let turn_id = marks.messages.get(ix).map(|sent| sent.turn_id.clone());
            marks.subagent_jump = turn_id.filter(|_| marks.is_subagent());
            marks.chosen = Some((ix, None));
            (marks.place.reading, marks.place.is_past_start) = (Some(ix), false);
            cx.notify();
            marks.is_subagent()
        });
        let marks = self.message_marks.read(cx);
        if let Some(sent) = marks.messages.get(ix).filter(|_| !is_subagent) {
            let (chat_id, sent) = (marks.chat.0.clone(), sent.clone());
            self.state.update(cx, |state, cx| {
                state.scroll_to_chat_turn(chat_id, sent.turn_id, Some(sent.item_id), cx);
            });
        }
        cx.notify();
    }

    pub(in crate::agent::chat_pane) fn jump_anchor_of(&self, item: &str) -> Option<JumpAnchorSlot> {
        let (wanted, slot) = self.turn_window.jump_anchor.as_ref()?;
        (wanted == item).then(|| slot.clone())
    }

    pub(in crate::agent::chat_pane) fn drop_jump(&self, cx: &mut Context<Self>) {
        let chat_id = self.last_chat_id.as_ref();
        self.state.update(cx, |state, _| {
            let jump = &mut state.pending_scroll_to_turn;
            jump.take_if(|jump| Some(&jump.chat_id) == chat_id);
        });
    }

    /// Loads the pages from the newest one up to the turn, and shows them once all are there.
    pub(in crate::agent::chat_pane) fn load_pages_to_turn(
        &mut self,
        chat_id: &str,
        turn_id: String,
        cx: &mut Context<Self>,
    ) {
        let jump_load = self.earlier_turns.jump_load.as_ref();
        if jump_load.is_some_and(|(wanted, _)| *wanted == turn_id) {
            return;
        }
        let state = self.state.read(cx);
        let Some(page) = state.chat_pages.get(chat_id).map(|chat| &chat.page) else {
            return;
        };
        let host_id = state.active_host_id();
        let (project, chat) = (page.project_id.clone(), page.chat_id.clone());
        let (runtime, mut cursor) = (state.runtime.clone(), page.next_cursor.clone());
        let is_in_newest = (page.turns.as_slice().iter()).any(|turn| turn.id.as_str() == turn_id);
        if is_in_newest {
            self.earlier_turns.clear();
            let pane = cx.entity();
            cx.defer(move |cx| pane.update(cx, |_, cx| cx.notify()));
            return;
        }
        let wanted = turn_id.clone();
        let pages = cx.background_spawn(async move {
            let mut pages = EarlierTurnsState::default();
            while let Some(at) = cursor {
                let (page, view) =
                    load_page(&runtime, host_id, project.clone(), chat.clone(), at.clone())?;
                let mut turns = page.turns.as_slice().iter();
                let is_found = turns.any(|turn| turn.id.as_str() == wanted);
                cursor = page.next_cursor.clone();
                pages.push_older_page(at, page, view, true);
                if is_found {
                    return Some(pages);
                }
            }
            None
        });
        let task = cx.spawn(async move |pane, cx| {
            let pages = pages.await;
            let _ = pane.update(cx, |pane, cx| {
                let revision = pane.earlier_turns.revision.wrapping_add(1);
                if let Some(mut pages) = pages {
                    pages.revision = revision;
                    pane.earlier_turns = pages;
                } else {
                    pane.earlier_turns.older.is_running = false;
                    pane.earlier_turns.jump_load = None;
                    pane.drop_jump(cx);
                    pane.state.update(cx, |state, cx| {
                        state.push_toast("Could not load that message. Try again.", true);
                        cx.notify();
                    });
                }
                cx.notify();
            });
        });
        self.earlier_turns.older.is_running = true;
        self.earlier_turns.jump_load = Some((turn_id, task));
        cx.notify();
    }
}

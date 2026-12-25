use gpui::{Context, Task};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::AcpChatPage;
use sage_ui_model::{ChatViewModel, project_chat_page};

use super::{ChatPane, MessageMarks};
use crate::agent::chat_pane::earlier_turns::EarlierTurnsState;
use crate::mermaid::JumpAnchorSlot;
use crate::runtime::BackendRuntime;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MessageStep {
    Previous,
    Next,
    Newest,
}

pub(in crate::agent::chat_pane) struct JumpLoad {
    turn_id: String,
    _task: Task<()>,
}

pub(in crate::agent::chat_pane) fn load_page(
    runtime: &BackendRuntime,
    project: SageProjectId,
    chat: SageChatId,
    cursor: PageCursor,
) -> Option<(AcpChatPage, ChatViewModel)> {
    let page = runtime.acp().load_chat_page(project, chat, Some(cursor));
    let page = page.ok()?;
    let view = project_chat_page(&page);
    Some((page, view))
}

impl MessageMarks {
    pub(in crate::agent::chat_pane) fn go(&mut self, step: MessageStep, cx: &mut Context<Self>) {
        let pane = self.pane();
        cx.defer(move |cx| {
            let _ = pane.update(cx, |pane, cx| pane.go_to_step(step, cx));
        });
    }
}

impl ChatPane {
    pub(crate) fn go_to_step(&mut self, step: MessageStep, cx: &mut Context<Self>) {
        let marks = self.message_marks.read(cx);
        let to = match step {
            MessageStep::Previous => marks.previous(),
            MessageStep::Next => marks.next(),
            MessageStep::Newest => None,
        };
        match to {
            Some(ix) => self.go_to_message(ix, cx),
            None if step == MessageStep::Previous => {}
            None if marks.is_subagent => {
                marks.scroll().scroll_to_bottom();
                cx.notify();
            }
            None => self.jump_to_latest_turns(cx),
        }
    }

    pub(in crate::agent::chat_pane) fn go_to_message(&mut self, ix: usize, cx: &mut Context<Self>) {
        let message = self
            .message_marks
            .update(cx, |marks, cx| marks.choose(ix, cx));
        let Some(message) = message else {
            return;
        };
        if self.message_marks.read(cx).is_subagent {
            self.message_marks
                .update(cx, |marks, _| marks.subagent_jump = Some(message.turn_id));
            cx.notify();
        } else if let Some(chat_id) = self.last_chat_id.clone() {
            self.state.update(cx, |state, cx| {
                state.scroll_to_chat_turn(chat_id, message.turn_id, Some(message.item_id), cx);
            });
        }
    }

    pub(in crate::agent::chat_pane) fn jump_anchor_of(
        &self,
        item_id: &str,
    ) -> Option<JumpAnchorSlot> {
        let (wanted, slot) = self.earlier_turns.jump_anchor.as_ref()?;
        (wanted == item_id).then(|| slot.clone())
    }

    pub(in crate::agent::chat_pane) fn drop_jump(&self, cx: &mut Context<Self>) {
        let chat_id = self.last_chat_id.as_ref();
        self.state.update(cx, |state, _| {
            let jump = &mut state.pending_scroll_to_turn;
            jump.take_if(|jump| Some(&jump.chat_id) == chat_id);
        });
    }

    pub(in crate::agent::chat_pane) fn show_newest_page_for_jump(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let jump = state.pending_scroll_to_turn.as_ref();
        let chat = state.chat_pages.get(chat_id);
        let is_in_newest = jump.zip(chat).is_some_and(|(jump, chat)| {
            let mut turns = chat.page.turns.as_slice().iter();
            jump.chat_id == chat_id && turns.any(|turn| turn.id.as_str() == jump.turn_id)
        });
        if is_in_newest && self.earlier_turns.newest_unloaded {
            self.earlier_turns.clear();
        }
    }

    pub(in crate::agent::chat_pane) fn load_pages_to_turn(
        &mut self,
        chat_id: &str,
        turn_id: &str,
        cx: &mut Context<Self>,
    ) {
        let jump_load = self.earlier_turns.jump_load.as_ref();
        if jump_load.is_some_and(|load| load.turn_id == turn_id) {
            return;
        }
        let state = self.state.read(cx);
        let Some(page) = state.chat_pages.get(chat_id).map(|chat| &chat.page) else {
            return;
        };
        let (project, chat) = (page.project_id.clone(), page.chat_id.clone());
        let (runtime, mut cursor) = (state.runtime.clone(), page.next_cursor.clone());
        let wanted = turn_id.to_owned();
        let task = cx.spawn(async move |pane, cx| {
            let mut found = EarlierTurnsState::default();
            let mut failure = Some("That message is no longer in this chat.");
            while let Some(at) = cursor.take() {
                let (runtime, request) = (runtime.clone(), at.clone());
                let (project, chat) = (project.clone(), chat.clone());
                let page = cx
                    .background_executor()
                    .spawn(async move { load_page(&runtime, project, chat, request) })
                    .await;
                let Some((page, view)) = page else {
                    failure = Some("Couldn't load that message. Try again.");
                    break;
                };
                let turns = page.turns.as_slice();
                if turns.iter().any(|turn| turn.id.as_str() == wanted) {
                    failure = None;
                } else {
                    cursor = page.next_cursor.clone();
                }
                found.push_older_page(at, page, view, true);
            }
            let _ = pane.update(cx, |pane, cx| {
                pane.earlier_turns.loading = false;
                if let Some(failure) = failure {
                    pane.earlier_turns.jump_load = None;
                    pane.state.update(cx, |state, cx| {
                        state.pending_scroll_to_turn = None;
                        state.push_toast(failure, true);
                        cx.notify();
                    });
                } else {
                    found.revision = pane.earlier_turns.revision.wrapping_add(1);
                    pane.earlier_turns = found;
                }
                cx.notify();
            });
        });
        self.earlier_turns.loading = true;
        self.earlier_turns.jump_load = Some(JumpLoad {
            turn_id: turn_id.to_owned(),
            _task: task,
        });
        cx.notify();
    }
}

mod content;
mod panel;
mod shown;

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, ScrollHandle, Subscription,
    Task, Window,
};
use gpui_component::input::{InputEvent, TextareaState};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use self::shown::Shown;
use crate::requests::{IGNORE_ANSWERS, SHOW_TICK, typed_answer};
use crate::state::{HeldAnswer, WorkbenchState};

const QUICK_STEP: Duration = Duration::from_millis(150);
const FADE_OUT: Duration = Duration::from_millis(70);
const SLIDE: Duration = Duration::from_millis(400);

pub(super) enum PeekEvent {
    Step { forward: bool },
    Close,
    Used,
}

pub(super) struct Peek {
    state: Entity<WorkbenchState>,
    thread: Option<PeekedThread>,
    shown: Option<Shown>,
    leaving: Option<(Shown, ScrollHandle)>,
    leave_task: Option<Task<()>>,
    seq: u64,
    moved: f32,
    can_step: [bool; 2],
    shown_at: Instant,
    asked_at: Instant,
    picked: Option<usize>,
    pick_task: Option<Task<()>>,
    reply: Entity<TextareaState>,
    draft: String,
    reply_error: Option<String>,
    scroll: ScrollHandle,
    slides: bool,
    slide_task: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, PartialEq)]
pub(super) struct PeekedThread {
    pub(super) project_id: String,
    pub(super) thread_id: String,
}

impl EventEmitter<PeekEvent> for Peek {}

impl Peek {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        let subscriptions =
            [
                cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx)),
                cx.subscribe_in(&reply, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => this.keep_draft(cx),
                        InputEvent::PressEnter { shift: false, .. } => this.send_reply(window, cx),
                        _ => {}
                    }
                }),
            ];
        let now = cx.background_executor().now();
        Self {
            state,
            thread: None,
            shown: None,
            leaving: None,
            leave_task: None,
            seq: 0,
            moved: 0.0,
            can_step: [false; 2],
            shown_at: now,
            asked_at: now,
            picked: None,
            pick_task: None,
            reply,
            draft: String::new(),
            reply_error: None,
            scroll: ScrollHandle::new(),
            slides: false,
            slide_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) const fn thread(&self) -> Option<&PeekedThread> {
        self.thread.as_ref()
    }

    pub(super) fn is_typing(&self, window: &Window, cx: &Context<impl Sized>) -> bool {
        self.thread.is_some() && self.reply.focus_handle(cx).is_focused(window)
    }

    pub(super) fn allow_steps(&mut self, can_step: [bool; 2], cx: &mut Context<Self>) {
        if self.can_step != can_step {
            self.can_step = can_step;
            cx.notify();
        }
    }

    pub(super) fn show(
        &mut self,
        thread: PeekedThread,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.thread.as_ref() == Some(&thread) {
            return;
        }
        self.send_held_answers(cx);
        let now = cx.background_executor().now();
        let was_open = self.thread.replace(thread.clone()).is_some();
        let fades = was_open && !cx.reduce_motion() && now - self.shown_at >= QUICK_STEP;
        let shown = self.shown.take();
        let scroll = std::mem::replace(&mut self.scroll, ScrollHandle::new());
        self.leaving = shown.filter(|_| fades).map(|shown| (shown, scroll));
        self.moved = match (fades, forward) {
            (false, _) => 0.0,
            (true, true) => 1.0,
            (true, false) => -1.0,
        };
        self.leave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE_OUT).await;
            let _ = this.update(cx, |this, cx| {
                this.leaving = None;
                cx.notify();
            });
        }));
        self.seq += 1;
        self.shown_at = now;
        if !was_open {
            self.slide(cx);
        }
        self.draft.clear();
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
        self.sync(window, cx);
        let title = self.shown.as_ref().map(|shown| shown.title.clone());
        let hint = format!("Reply to {}…", title.unwrap_or_default());
        self.reply
            .update(cx, |reply, cx| reply.set_placeholder(hint, window, cx));
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_held_answers(cx);
        if self.thread.take().is_none() {
            return;
        }
        self.slide(cx);
        self.sync(window, cx);
        cx.notify();
    }

    pub(super) fn open_chat(&mut self, cx: &mut Context<Self>) -> bool {
        self.send_held_answers(cx);
        let Some(thread) = self.thread.clone() else {
            return false;
        };
        self.state.update(cx, |state, cx| {
            state.open_chat_in_agent(&thread.project_id, thread.thread_id, cx)
        })
    }

    fn open_file(&mut self, file: ResourceRef, cx: &mut Context<Self>) {
        if self.open_chat(cx) {
            self.state.update(cx, |state, cx| {
                state.open_diff_in_right_pane(file, cx);
            });
        }
    }

    pub(super) fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((_, card)) = self.shown.as_ref().and_then(|s| s.request.as_ref()) else {
            return;
        };
        if index >= card.choices.len() || self.ignores_answers(cx) {
            return;
        }
        self.picked = Some(index);
        let tick = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            SHOW_TICK
        };
        self.pick_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(tick).await;
            let _ = this.update(cx, |this, cx| {
                this.hold_picked(cx);
            });
        }));
        cx.emit(PeekEvent::Used);
        cx.notify();
    }

    fn hold_picked(&mut self, cx: &mut Context<Self>) {
        let request = self.shown.as_ref().and_then(|s| s.request.as_ref());
        let choice = self
            .picked
            .take()
            .zip(request)
            .and_then(|(index, (_, card))| card.choices.get(index).cloned());
        if let Some(choice) = choice {
            self.hold(choice.decision, None, cx);
        }
    }

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_owned();
        let (Some(thread), Some(shown)) = (self.thread.clone(), &self.shown) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let request = shown.request.as_ref().filter(|(_, card)| card.takes_reply);
        if let Some((request, _)) = request {
            if self.ignores_answers(cx) {
                return;
            }
            match typed_answer(request, &text) {
                Ok((decision, follow_up)) => {
                    if !self.hold(decision, follow_up, cx) {
                        return;
                    }
                }
                Err(error) => {
                    self.reply_error = Some(error);
                    cx.notify();
                    return;
                }
            }
        } else {
            self.state.update(cx, |state, cx| {
                state.send_after_answer(&thread.project_id, &thread.thread_id, text, cx);
            });
        }
        self.set_reply("", window, cx);
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sent) = self.shown.as_ref().and_then(|shown| shown.sent.as_ref()) else {
            return;
        };
        let request_id = sent.request_id.clone();
        let held = self
            .state
            .update(cx, |state, cx| state.undo_answer(&request_id, cx));
        if let Some(text) = held.as_ref().and_then(HeldAnswer::typed_text) {
            let text = join_texts(text, &self.reply.read(cx).value());
            self.set_reply(&text, window, cx);
        }
        cx.emit(PeekEvent::Used);
    }

    fn set_reply(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reply.update(cx, |reply, cx| {
            reply.set_value(text.to_owned(), window, cx);
        });
        self.keep_draft(cx);
    }

    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        self.reply_error = None;
        self.draft = self.reply.read(cx).value().to_string();
        if let Some(thread) = &self.thread {
            self.state.update(cx, |state, _| {
                state.set_composer_draft(&thread.thread_id, self.draft.clone());
            });
        }
        cx.notify();
    }

    fn show_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = &self.thread else {
            return;
        };
        let state = self.state.read(cx);
        let draft = state.composer_drafts.get(&thread.thread_id);
        let draft = draft.map_or("", String::as_str);
        let text = match state.restored_drafts.get(&thread.thread_id) {
            Some(unsent) => join_texts(unsent, draft),
            None if draft != self.draft => draft.to_owned(),
            None => return,
        };
        let thread_id = thread.thread_id.clone();
        self.state.update(cx, |state, _| {
            state.restored_drafts.remove(&thread_id);
        });
        self.set_reply(&text, window, cx);
    }

    fn hold(
        &mut self,
        decision: PermissionDecision,
        follow_up: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((request, _)) = self.shown.as_ref().and_then(|s| s.request.as_ref()) else {
            return false;
        };
        let held = self.state.update(cx, |state, cx| {
            state.hold_answer(request, decision, follow_up, cx)
        });
        self.picked = None;
        cx.notify();
        held
    }

    fn send_held_answers(&mut self, cx: &mut Context<Self>) {
        self.hold_picked(cx);
        if let (Some(_), Some(shown)) = (&self.thread, &self.shown) {
            self.state.update(cx, |state, cx| {
                state.send_held_answers_of(&shown.chat_ids, cx);
            });
        }
    }

    fn ignores_answers(&self, cx: &Context<Self>) -> bool {
        self.thread.is_none()
            || self.picked.is_some()
            || cx.background_executor().now() - self.asked_at < IGNORE_ANSWERS
    }

    fn slide(&mut self, cx: &mut Context<Self>) {
        self.slides = true;
        self.slide_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLIDE).await;
            let _ = this.update(cx, |this, cx| {
                this.slides = false;
                if this.thread.is_none() {
                    this.shown = None;
                }
                cx.notify();
            });
        }));
    }

    fn load(&self, cx: &mut Context<Self>) {
        if let Some(thread) = &self.thread {
            self.state.update(cx, |state, cx| {
                state.ensure_threads([(&*thread.project_id, &*thread.thread_id)], cx);
            });
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).window_mode != WorkbenchWindowMode::Surface {
            return;
        }
        let Some(thread) = &self.thread else {
            self.state
                .update(cx, |state, cx| state.set_peeked_chats(Vec::new(), cx));
            return;
        };
        self.load(cx);
        let Some(shown) = Shown::new(self.state.read(cx), &thread.thread_id) else {
            cx.emit(PeekEvent::Close);
            return;
        };
        self.show_draft(window, cx);
        let before = self.shown.as_ref();
        if before == Some(&shown) {
            return;
        }
        if before.and_then(Shown::request_id) != shown.request_id() || before.is_none() {
            self.asked_at = cx.background_executor().now();
            (self.picked, self.pick_task, self.reply_error) = (None, None, None);
        }
        let chats = shown.chat_ids.clone();
        self.shown = Some(shown);
        self.state
            .update(cx, |state, cx| state.set_peeked_chats(chats, cx));
        cx.notify();
    }
}

fn join_texts(unsent: &str, typed: &str) -> String {
    if typed.trim().is_empty() {
        unsent.to_owned()
    } else {
        format!("{unsent}\n\n{typed}")
    }
}

mod answers;
mod content;
mod panel;
mod pull_requests;
mod shown;

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, TextareaState};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use self::answers::Reading;
pub(super) use self::panel::width_beside_page;
use self::shown::Shown;
use crate::requests::{RequestChoice, typed_answer};
use crate::state::{HeldAnswer, SurfacePage, WorkbenchState};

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
    leaving: Option<(Shown, Reading)>,
    leave_task: Option<Task<()>>,
    seq: u64,
    moved: f32,
    can_step: [bool; 2],
    shown_at: Instant,
    asked_at: Instant,
    selected: Option<usize>,
    picked: Option<(usize, RequestChoice, bool)>,
    pick_task: Option<Task<()>>,
    reply: Entity<TextareaState>,
    draft: String,
    reply_error: Option<String>,
    reading: Reading,
    slides: bool,
    slide_task: Option<Task<()>>,
    branch_task: Option<Task<()>>,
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
            selected: None,
            picked: None,
            pick_task: None,
            reply,
            draft: String::new(),
            reply_error: None,
            reading: Reading::default(),
            slides: false,
            slide_task: None,
            branch_task: None,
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
        let reading = std::mem::take(&mut self.reading);
        self.leaving = shown.filter(|_| fades).map(|shown| (shown, reading));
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
        let shown = self.shown.as_ref();
        let request = shown.and_then(|shown| Some(&shown.request.as_ref()?.0));
        self.state.update(cx, |state, cx| {
            let chat_id = state.chat_to_open(&thread.thread_id, request);
            state.open_chat_in_agent(&thread.project_id, chat_id, cx)
        })
    }

    fn open_file(&mut self, file: ResourceRef, cx: &mut Context<Self>) {
        if self.open_chat(cx) {
            self.state.update(cx, |state, cx| {
                state.open_diff_in_right_pane(file, cx);
            });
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
                state.reply_to_thread(&thread.project_id, &thread.thread_id, text, cx);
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
            self.state.update(cx, |state, cx| {
                state.set_composer_draft(&thread.thread_id, self.draft.clone(), cx);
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

    fn send_held_answers(&mut self, cx: &mut Context<Self>) {
        self.hold_picked(cx);
        if let (Some(_), Some(shown)) = (&self.thread, &self.shown) {
            self.state.update(cx, |state, cx| {
                state.send_held_answers_of(&shown.chat_ids, cx);
            });
        }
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

    fn load_branch(&mut self, project_id: &str, cx: &Context<Self>) {
        let state = self.state.read(cx);
        if !state.sidebar_show_branches {
            self.branch_task = None;
            return;
        }
        let runtime = state.runtime.clone();
        let project_id = project_id.to_owned();
        let branch = cx.background_spawn(async move {
            let hint = runtime.repo_state().project_branch_hint(&project_id)?;
            hint.label().map(|branch| branch.to_owned().into())
        });
        self.branch_task = Some(cx.spawn(async move |this, cx| {
            let branch = branch.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(shown) = &mut this.shown
                    && shown.branch != branch
                {
                    shown.branch = branch;
                    cx.notify();
                }
            });
        }));
    }

    fn open_url(&mut self, url: String, cx: &mut Context<Self>) {
        if self.open_chat(cx) {
            self.state.update(cx, |state, cx| {
                state.open_or_focus_browser_url(url, cx);
            });
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let in_surface = state.window_mode == WorkbenchWindowMode::Surface;
        let is_covered = state.overlay.is_some() || state.lightbox.is_some();
        if !in_surface || state.surface_page != SurfacePage::Threads || is_covered {
            self.take_selected(cx);
        }
        if !in_surface {
            return;
        }
        let Some(thread) = &self.thread else {
            self.state
                .update(cx, |state, cx| state.set_peeked_chats(Vec::new(), cx));
            return;
        };
        self.load(cx);
        let state = self.state.read(cx);
        let show_branch = state.sidebar_show_branches;
        let Some(mut shown) = Shown::new(state, &thread.thread_id) else {
            cx.emit(PeekEvent::Close);
            return;
        };
        self.show_draft(window, cx);
        let before = self.shown.as_ref();
        shown.branch = before
            .filter(|_| show_branch)
            .and_then(|before| before.branch.clone());
        if before == Some(&shown) {
            return;
        }
        if before.and_then(Shown::request_id) != shown.request_id() || before.is_none() {
            self.asked_at = cx.background_executor().now();
            (self.selected, self.picked) = (None, None);
            (self.pick_task, self.reply_error) = (None, None);
            self.reading.question = Default::default();
        }
        let chats = shown.chat_ids.clone();
        if let Some(thread) = &mut self.thread {
            thread.project_id.clone_from(&shown.project_id);
        }
        self.load_branch(&shown.project_id, cx);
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

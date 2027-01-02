mod answers;
mod content;
mod panel;
mod pull_requests;
mod reply;
mod shown;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, TextareaState};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;

use self::answers::Reading;
pub(super) use self::panel::width_beside_page;
use self::pull_requests::request_missing_body_previews;
use self::shown::Shown;
use sage_gpui_chat::requests::RequestChoice;
use sage_gpui_core::state::{SurfacePage, ThreadKey, WorkbenchState};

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
    reply_to: Option<String>,
    is_typed: bool,
    reply_error: Option<String>,
    reading: Reading,
    slides: bool,
    slide_task: Option<Task<()>>,
    branch_task: Option<Task<()>>,
    requested_pr_body_urls: HashSet<String>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct PeekedThread {
    pub(super) host_id: HostId,
    pub(super) project_id: String,
    pub(super) thread_id: String,
}

impl PeekedThread {
    pub(super) fn key(&self) -> ThreadKey {
        ThreadKey::new(self.host_id, self.thread_id.clone())
    }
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
                        InputEvent::Change => this.keep_typed(window, cx),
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
            reply_to: None,
            is_typed: false,
            reply_error: None,
            reading: Reading::default(),
            slides: false,
            slide_task: None,
            branch_task: None,
            requested_pr_body_urls: HashSet::new(),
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
        self.requested_pr_body_urls.clear();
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
        self.stop_reply(window, cx);
        self.sync(window, cx);
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_held_answers(cx);
        self.requested_pr_body_urls.clear();
        if self.thread.take().is_none() {
            return;
        }
        self.state.update(cx, |state, _| {
            state.cancel_thread_detail_load();
        });
        self.slide(cx);
        self.sync(window, cx);
        cx.notify();
    }

    pub(super) fn open_chat(&mut self, cx: &mut Context<Self>) -> bool {
        self.send_held_answers(cx);
        let Some(thread) = self.thread.clone() else {
            return false;
        };
        let shown = self.shown.as_ref().map(|shown| shown.opens.clone());
        self.state.update(cx, |state, cx| {
            state.open_chat_of_host(
                thread.host_id,
                &thread.project_id,
                shown.unwrap_or(thread.thread_id),
                cx,
            )
        })
    }

    fn open_file(&mut self, file: ResourceRef, cx: &mut Context<Self>) {
        if self.open_chat(cx) {
            self.state.update(cx, |state, cx| {
                state.open_diff_in_right_pane(file, cx);
            });
        }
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
                state.request_thread_detail(
                    thread.host_id,
                    &thread.project_id,
                    &thread.thread_id,
                    cx,
                );
            });
        }
    }

    fn load_branch(&mut self, host_id: HostId, project_id: &str, cx: &Context<Self>) {
        let state = self.state.read(cx);
        if !state.sidebar_show_branches {
            self.branch_task = None;
            return;
        }
        let runtime = state.runtime.clone();
        let project_id = project_id.to_owned();
        let branch = cx.background_spawn(async move {
            let hint = runtime.project_branch_hint(host_id, &project_id)?;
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
        let is_covered = state.is_covered();
        if !in_surface || state.surface_page != SurfacePage::Threads || is_covered {
            self.take_selected(cx);
        }
        if !in_surface {
            return;
        }
        let Some(thread) = self.thread.clone() else {
            self.state
                .update(cx, |state, cx| state.set_peeked_chats(Vec::new(), cx));
            return;
        };
        self.load(cx);
        let state = self.state.read(cx);
        let show_branch = state.sidebar_show_branches;
        let Some(mut shown) = Shown::new(state, thread.host_id, &thread.thread_id) else {
            cx.emit(PeekEvent::Close);
            return;
        };
        request_missing_body_previews(&shown, &mut self.requested_pr_body_urls, state);
        self.aim_reply(&shown.opens, window, cx);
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
        self.load_branch(shown.host_id, &shown.project_id, cx);
        self.shown = Some(shown);
        self.state
            .update(cx, |state, cx| state.set_peeked_chats(chats, cx));
        cx.notify();
    }
}

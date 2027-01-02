//! The question for a password, passphrase or code while a remote computer signs you in.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement,
    ParentElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, Sizable as _};
use sage_remote_transport::sign_in::Secret;

use sage_gpui_core::runtime::SignInQuestion;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::ui::{ButtonTone, Dialog, REMOTE_COMPUTER_ICON, over_window};

const STILL_TYPING: Duration = Duration::from_millis(1500);

pub(super) struct SignInDialog {
    state: Entity<WorkbenchState>,
    question: Option<SignInQuestion>,
    answer: Entity<InputState>,
    focus: FocusHandle,
    focus_before: Option<FocusHandle>,
    last_key: Rc<Cell<Option<Instant>>>,
    _subscriptions: [Subscription; 2],
}

impl SignInDialog {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let answer = cx.new(|cx| InputState::new(window, cx).masked(true));
        let enter = cx.subscribe_in(&answer, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.finish(true, window, cx);
            }
        });
        let last_key = Rc::<Cell<Option<Instant>>>::default();
        let noted = Rc::clone(&last_key);
        let keys = cx.intercept_keystrokes(move |_, _, _| noted.set(Some(Instant::now())));
        Self {
            state,
            question: None,
            answer,
            focus: cx.focus_handle(),
            focus_before: None,
            last_key,
            _subscriptions: [enter, keys],
        }
    }

    pub(super) const fn is_open(&self) -> bool {
        self.question.is_some()
    }

    pub(super) fn end_typing_elsewhere(&self) {
        self.last_key.set(None);
    }

    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.state.read(cx).hosts.sign_in_question.clone();
        if next == self.question {
            return;
        }
        let is_opening = self.question.is_none();
        if is_opening {
            self.focus_before = window.focused(cx);
        }
        self.question = next;
        self.answer.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_masked(true, window, cx);
        });
        if self.is_open() {
            let typed_elsewhere = is_opening
                && (self.last_key.get()).is_some_and(|last| last.elapsed() < STILL_TYPING);
            let field = self.answer.focus_handle(cx);
            window.focus(if typed_elsewhere { &self.focus } else { &field }, cx);
        } else if let Some(before) = self.focus_before.take() {
            window.focus(&before, cx);
        }
        cx.notify();
    }

    fn finish(&mut self, send: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = &self.question else {
            return;
        };
        let typed = Secret::new(self.answer.read(cx).value().to_string());
        if send && typed.is_empty() {
            return;
        }
        self.end_typing_elsewhere();
        let answer = send.then_some(typed);
        let id = question.id;
        self.state.update(cx, |state, cx| {
            state.runtime.answer_sign_in(id, answer);
            state.show_sign_in_question(cx);
        });
        self.sync(window, cx);
    }

    pub(super) fn render(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let question = self.question.as_ref()?;
        let palette = self.state.read(cx).palette();
        let act = |send: bool| {
            let view = cx.weak_entity();
            move |window: &mut Window, cx: &mut gpui::App| {
                let _ = view.update(cx, |view, cx| view.finish(send, window, cx));
            }
        };
        let field = div()
            .mt(px(4.0))
            .child(
                Input::new(&self.answer)
                    .aria_label(question.words.clone())
                    .small()
                    .mask_toggle(),
            )
            .into_any_element();
        let card = Dialog {
            id: "sign-in-dialog",
            title: format!("Sign in to {}", question.computer).into(),
            detail: question.words.clone().into(),
            icon: Icon::new(REMOTE_COMPUTER_ICON).text_color(palette.accent),
            buttons: Vec::new(),
            focus: self.focus.clone(),
            palette,
        }
        .button("sign-in-cancel", "Cancel", ButtonTone::Plain, act(false))
        .button("sign-in-send", "Sign in", ButtonTone::Primary, act(true))
        .card(Some(field));
        Some(over_window(
            card,
            &self.focus,
            &self.answer.focus_handle(cx),
            palette,
            act(false),
            window,
            cx,
        ))
    }
}

use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke, Window};

use super::NowPage;
use crate::requests::typed_text;

fn number(keystroke: &Keystroke) -> Option<usize> {
    let number = keystroke.key.parse().ok()?;
    (1..=9).contains(&number).then_some(number)
}

impl NowPage {
    pub(super) fn follow_idle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = self.state.read(cx).root_focus_handle.clone() {
            self._subscriptions
                .push(cx.on_focus(&root, window, Self::take_idle_focus));
        }
        self.take_idle_focus(window, cx);
    }

    pub(super) fn take_idle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.state.read(cx).root_focus_handle.as_ref();
        let idle = window
            .focused(cx)
            .is_none_or(|focused| root == Some(&focused));
        if idle {
            self.take_focus(window, cx);
        }
    }

    pub(super) fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sig.as_ref().is_some_and(|sig| !sig.covered) {
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn set_numbers(&mut self, on: bool, cx: &mut Context<Self>) {
        self.numbers_off = !on;
        if let Some(card) = self.front_card() {
            card.update(cx, |card, cx| {
                if card.shows_numbers != on {
                    card.shows_numbers = on;
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let mut contexts = window.context_stack().into_iter();
        let writing = contexts.any(|context| context.contains("Input"));
        if writing {
            return;
        }
        if typed_text(key).is_some()
            && let Some(card) = self.front_card()
        {
            card.update(cx, |card, cx| card.wait_to_answer(cx));
        }
        if key.modifiers.modified() {
            return;
        }
        let Some(number) = number(key) else {
            if matches!(key.key.as_str(), "tab" | "escape") {
                self.set_numbers(true, cx);
            }
            return;
        };
        let held = event.is_held || self.number_down == Some(number);
        self.number_down = Some(number);
        let composing = self.composer.read(cx).contains_focus(window, cx);
        let covered = self.sig.as_ref().is_none_or(|sig| sig.covered);
        if held || composing || covered || self.numbers_off || self.model.error.is_some() {
            return;
        }
        if let Some(card) = self.front_card().cloned() {
            card.update(cx, |card, cx| {
                if card.answers_by_number() {
                    cx.stop_propagation();
                    card.choose(number - 1, cx);
                }
            });
        }
    }

    pub(super) fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if number(&event.keystroke) == self.number_down {
            self.number_down = None;
        }
    }
}

use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke, Subscription, Window};

use super::NowPage;
use super::inbox_card::InboxCard;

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
            let nothing_waits = self.model.ready && self.front_card().is_none();
            let place = if nothing_waits {
                self.composer_focus(cx)
            } else {
                self.focus.clone()
            };
            window.focus(&place, cx);
        }
    }

    pub(super) fn set_numbers(&mut self, on: bool, cx: &mut Context<Self>) {
        self.numbers_off = !on;
        self.sync_numbers(cx);
    }

    pub(super) const fn shows_numbers(&self) -> bool {
        !self.numbers_off && !self.is_composing
    }

    pub(super) fn sync_numbers(&self, cx: &mut Context<Self>) {
        let shown = self.shows_numbers();
        if let Some(card) = self.front_card() {
            card.update(cx, |card, cx| {
                if card.shows_numbers != shown {
                    card.shows_numbers = shown;
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn hide_numbers_while_composing(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        let message = self.composer_focus(cx);
        let entered = cx.on_focus_in(&message, window, |page, _, cx| {
            page.is_composing = true;
            page.sync_numbers(cx);
        });
        let left = cx.on_focus_out(&message, window, |page, _, _, cx| {
            page.is_composing = false;
            page.sync_numbers(cx);
        });
        [entered, left]
    }

    pub(super) fn take_selected(&self, cx: &mut Context<Self>) -> Option<usize> {
        self.front_card()?
            .clone()
            .update(cx, InboxCard::take_selected)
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
        let modified = key.modifiers.modified();
        let number = number(key).filter(|_| !modified);
        let held = event.is_held || (number.is_some() && self.number_down == number);
        let selected = (!held).then(|| self.take_selected(cx)).flatten();
        if writing {
            return;
        }
        if !modified && matches!(key.key.as_str(), "tab" | "escape") {
            self.set_numbers(true, cx);
        }
        self.number_down = number.or(self.number_down);
        if held {
            return;
        }
        let Some(card) = self.front_card().cloned() else {
            return;
        };
        let composing = self.composer.read(cx).contains_focus(window, cx);
        let covered = self.sig.as_ref().is_none_or(|sig| sig.covered);
        if composing || covered || self.numbers_off || self.model.error.is_some() {
            return;
        }
        let (index, by_number) = match (number, selected) {
            (Some(number), _) => (number - 1, true),
            (None, Some(index)) if key.key == "enter" && !modified => (index, false),
            _ => return,
        };
        if !card.read(cx).answers_by_number() {
            return;
        }
        cx.stop_propagation();
        if by_number && !self.state.read(cx).open_requests.numbers.counts() {
            return;
        }
        card.update(cx, |card, cx| card.choose(index, by_number, cx));
        if card.read(cx).selected.is_some() {
            self.take_focus(window, cx);
        }
    }

    pub(super) fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if number(&event.keystroke) == self.number_down {
            self.number_down = None;
        }
    }
}

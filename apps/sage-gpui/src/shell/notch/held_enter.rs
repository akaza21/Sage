use std::time::Duration;

use gpui::{Context, KeyUpEvent, Subscription, Window};

use super::{Mode, Notch};
use crate::shell::WorkbenchView;

const LONGEST_REPEAT_DELAY: Duration = Duration::from_secs(1);
const RELEASE_BETWEEN_REPEATS: Duration = Duration::from_millis(30);

impl Notch {
    pub(super) fn watch_keys(cx: &mut Context<Self>) -> Subscription {
        let this = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            let is_enter = event.keystroke.key == "enter";
            let _ = this.update(cx, |this, cx| {
                let now = cx.background_executor().now();
                let held_until = this.enter_held_until.take();
                let repeats = is_enter && held_until.is_some_and(|until| now <= until);
                let takes_keys =
                    matches!(this.layer.mode, Mode::Open | Mode::Search | Mode::QuickOpen);
                if is_enter && (repeats || takes_keys) {
                    this.enter_held_until = Some(now + LONGEST_REPEAT_DELAY);
                }
                if repeats {
                    cx.stop_propagation();
                }
            });
        })
    }
}

impl WorkbenchView {
    pub(in crate::shell) fn on_key_up(
        &mut self,
        event: &KeyUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "enter" {
            let end = cx.background_executor().now() + RELEASE_BETWEEN_REPEATS;
            self.notch.update(cx, |notch, _| {
                notch.enter_held_until = notch.enter_held_until.map(|until| until.min(end));
            });
        }
    }
}

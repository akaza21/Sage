use std::time::Duration;

use gpui::{Context, KeyUpEvent, Subscription, Window};

use super::{Mode, Notch};
use crate::shell::WorkbenchView;

const LONGEST_REPEAT_DELAY: Duration = Duration::from_secs(1);

impl Notch {
    pub(super) fn watch_keys(cx: &mut Context<Self>) -> Subscription {
        let this = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            let is_enter = event.keystroke.key == "enter";
            let _ = this.update(cx, |this, cx| {
                let now = cx.background_executor().now();
                let last = this.enter_at.take().filter(|_| is_enter);
                let repeats = last.is_some_and(|at| now - at <= LONGEST_REPEAT_DELAY);
                let takes_keys =
                    matches!(this.layer.mode, Mode::Open | Mode::Search | Mode::QuickOpen);
                if is_enter && (repeats || takes_keys) {
                    this.enter_at = Some(now);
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
            self.notch.update(cx, |notch, _| notch.enter_at = None);
        }
    }
}

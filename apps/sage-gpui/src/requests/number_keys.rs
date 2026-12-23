use std::time::{Duration, Instant};

use gpui::{App, Keystroke};

use super::{IGNORE_ANSWERS, SHOW_TICK};

const NUMBER_TICK: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(crate) struct NumberKeys {
    last_key: Option<Instant>,
    first_key: Option<String>,
    counts: bool,
    typed_over: bool,
}

impl NumberKeys {
    pub(crate) fn note(&mut self, keystroke: &Keystroke, now: Instant) {
        let key = &keystroke.key;
        if key == "tab" {
            return;
        }
        let last = self.last_key.replace(now);
        self.counts = last.is_none_or(|last| now.duration_since(last) >= IGNORE_ANSWERS);
        if self.counts {
            self.first_key = Some(key.clone());
            self.typed_over = false;
        } else if types_text(keystroke) && self.first_key.as_ref() != Some(key) {
            self.typed_over = true;
        }
    }

    pub(crate) const fn counts(&self) -> bool {
        self.counts
    }

    pub(crate) const fn typed_over(&self) -> bool {
        self.typed_over
    }
}

fn types_text(keystroke: &Keystroke) -> bool {
    let text = keystroke.key_char.as_deref();
    text.is_some_and(|text| !text.is_empty() && !text.contains(char::is_control))
}

pub(crate) fn answer_tick(by_number: bool, cx: &App) -> Duration {
    if by_number {
        NUMBER_TICK
    } else if cx.reduce_motion() {
        Duration::ZERO
    } else {
        SHOW_TICK
    }
}

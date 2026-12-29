use std::cell::Cell;
use std::rc::Rc;

use gpui::{EntityId, IntoElement, ScrollHandle, Styled as _, canvas, px};

/// Whether a text that scrolls was seen to its end.
#[derive(Default)]
pub(crate) struct ReadMark {
    pub(crate) scroll: ScrollHandle,
    reached_end: Rc<Cell<bool>>,
}

impl ReadMark {
    pub(crate) fn is_cut(&self) -> bool {
        self.scroll.max_offset().y > px(1.0)
    }

    pub(crate) fn hides_end(&self) -> bool {
        self.is_cut() && !self.reached_end.get()
    }

    pub(crate) fn watch(&self, view: EntityId) -> impl IntoElement + use<> {
        let now = Self {
            scroll: self.scroll.clone(),
            reached_end: self.reached_end.clone(),
        };
        let drawn = (self.is_cut(), self.hides_end());
        canvas(
            move |_, window, cx| {
                let left = now.scroll.max_offset().y + now.scroll.offset().y;
                if now.is_cut() && left <= px(1.0) {
                    now.reached_end.set(true);
                }
                if (now.is_cut(), now.hides_end()) != drawn {
                    window.defer(cx, move |_, cx| cx.notify(view));
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_0()
    }
}

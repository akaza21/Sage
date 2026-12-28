use gpui::{
    Div, ElementId, EntityId, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

use super::{ReadMark, RequestCard, RequestChoice, offered, request_text};
use crate::theme::SagePalette;

#[derive(Default)]
pub(crate) struct RequestTextBox {
    pub(crate) read: ReadMark,
    shows_all: bool,
}

impl RequestTextBox {
    pub(crate) fn offered<'a>(
        &self,
        card: &'a RequestCard,
    ) -> impl Iterator<Item = Option<&'a RequestChoice>> + use<'a> {
        offered(&card.choices, !self.shows_all && self.read.hides_end())
    }

    pub(crate) fn show_all(&mut self) {
        self.shows_all = true;
        self.read.scroll.scroll_to_bottom();
    }

    pub(crate) fn render(
        &self,
        id: impl Into<ElementId>,
        card: &RequestCard,
        question_px: f32,
        [closed_height, opened_height]: [f32; 2],
        view: EntityId,
        palette: &SagePalette,
    ) -> Stateful<Div> {
        let height = if self.shows_all {
            opened_height
        } else {
            closed_height
        };
        div()
            .id(id)
            .relative()
            .child(
                div()
                    .id("request-text")
                    .max_h(px(height))
                    .overflow_y_scroll()
                    .track_scroll(&self.read.scroll)
                    .pr(px(10.0))
                    .child(request_text(card, question_px, palette)),
            )
            .child(self.read.watch(view))
            .when(self.read.is_cut(), |text| {
                text.child(Scrollbar::vertical(&self.read.scroll).mode(ScrollbarMode::Always))
            })
    }
}

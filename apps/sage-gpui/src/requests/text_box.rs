use gpui::{
    Div, ElementId, EntityId, InteractiveElement as _, ParentElement as _, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Styled as _, canvas, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};

use super::{RequestCard, RequestChoice, is_cut, offered, request_text};
use crate::theme::SagePalette;

#[derive(Default)]
pub(crate) struct RequestTextBox {
    pub(crate) scroll: ScrollHandle,
    shows_all: bool,
}

impl RequestTextBox {
    pub(crate) fn offered<'a>(
        &self,
        card: &'a RequestCard,
    ) -> impl Iterator<Item = Option<&'a RequestChoice>> + use<'a> {
        offered(&card.choices, !self.shows_all && is_cut(&self.scroll))
    }

    pub(crate) fn show_all(&mut self) {
        self.shows_all = true;
        self.scroll.scroll_to_bottom();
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
        let (cut, measured) = (is_cut(&self.scroll), self.scroll.clone());
        div()
            .id(id)
            .relative()
            .child(
                div()
                    .id("request-text")
                    .max_h(px(height))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr(px(10.0))
                    .child(request_text(card, question_px, palette)),
            )
            .child(
                canvas(
                    move |_, window, cx| {
                        if is_cut(&measured) != cut {
                            window.defer(cx, move |_, cx| cx.notify(view));
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .when(cut, |text| {
                text.child(Scrollbar::vertical(&self.scroll).mode(ScrollbarMode::Always))
            })
    }
}

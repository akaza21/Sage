use gpui::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    WeakEntity, Window, div,
};

use super::ChatPane;
use super::return_banner::{LoadedChatBodyProps, render_transcript};
use crate::surface::AGES_CHANGE_AFTER;

pub(super) struct Transcript {
    pane: WeakEntity<ChatPane>,
    pub(super) props: LoadedChatBodyProps,
    _pane_changes: Subscription,
    _ages: Task<()>,
}

impl Transcript {
    pub(super) fn new(pane: &Entity<ChatPane>, cx: &mut Context<Self>) -> Self {
        Self {
            pane: pane.downgrade(),
            props: LoadedChatBodyProps::default(),
            _pane_changes: cx.observe(pane, |_, _, cx| cx.notify()),
            _ages: cx.spawn(async move |transcript, cx| {
                loop {
                    cx.background_executor().timer(AGES_CHANGE_AFTER).await;
                    if transcript.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }),
        }
    }
}

impl Render for Transcript {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let props = &self.props;
        let drawn = self
            .pane
            .update(cx, |pane, cx| render_transcript(pane, props, window, cx));
        div().size_full().children(drawn.ok())
    }
}

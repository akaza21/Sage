use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement as _, Render, StyleRefinement,
    Styled as _, Subscription, Task, WeakEntity, Window, div,
};

use super::ChatPane;
use super::return_banner::{LoadedChatBodyProps, render_transcript};
use crate::surface::AGES_CHANGE_AFTER;
use crate::ui::cached_unless_screen_reader;

pub(super) struct Transcript {
    pane: WeakEntity<ChatPane>,
    pub(super) props: LoadedChatBodyProps,
    _pane_changes: Subscription,
    _ages: Task<()>,
}

impl Transcript {
    pub(super) fn new(pane: &Entity<ChatPane>, cx: &mut Context<Self>) -> Self {
        let weak_pane = pane.downgrade();
        Self {
            pane: weak_pane.clone(),
            props: LoadedChatBodyProps::default(),
            _pane_changes: cx.observe(pane, |_, _, cx| cx.notify()),
            _ages: cx.spawn(async move |transcript, cx| {
                loop {
                    cx.background_executor().timer(AGES_CHANGE_AFTER).await;
                    let should_notify = weak_pane
                        .read_with(cx, |pane, cx| {
                            let s = pane.state.read(cx);
                            pane.slot.is_on_screen(s)
                                && !s.is_covered()
                                && pane.last_chat_id.is_some()
                        })
                        .ok();
                    match should_notify {
                        None => return,
                        Some(false) => continue,
                        Some(true) => {
                            if transcript.update(cx, |_, cx| cx.notify()).is_err() {
                                return;
                            }
                        }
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

impl ChatPane {
    pub(crate) fn render_cached(chat: &Entity<Self>, window: &Window, cx: &App) -> AnyElement {
        let pane = chat.read(cx);
        let is_resting = !pane.shimmer_clock.read(cx).is_active();
        if is_resting && pane.composer.read(cx).contains_focus(window, cx) {
            chat.clone().into_any_element()
        } else {
            let full_size = StyleRefinement::default().size_full();
            cached_unless_screen_reader(chat.clone(), full_size, window)
        }
    }
}

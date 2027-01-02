use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement as _, Render, StyleRefinement,
    Styled as _, WeakEntity, Window, div,
};

use super::ChatPane;
use super::return_banner::{LoadedChatBodyProps, render_transcript};
use sage_gpui_core::ui::cached_unless_screen_reader;

/// Isolated transcript view (`#1422`).
///
/// Does NOT blindly observe `ChatPane` or run a full-transcript 60s age timer:
/// - `ChatPane` notifies `Transcript` strictly when `LoadedChatBodyProps` (including
///   `transcript_sig`) changes, so approval-input typing, composer edits, peer split-pane
///   streaming, and header-only updates trigger 0 `Transcript::render` passes.
/// - Relative message ages update in isolated `RelativeAgeLeaf` views driven by `AgeClock`.
pub(super) struct Transcript {
    pane: WeakEntity<ChatPane>,
    pub(super) props: LoadedChatBodyProps,
}

impl Transcript {
    pub(super) fn new(pane: &Entity<ChatPane>) -> Self {
        Self {
            pane: pane.downgrade(),
            props: LoadedChatBodyProps::default(),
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
    pub fn render_cached(chat: &Entity<Self>, window: &Window, cx: &App) -> AnyElement {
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

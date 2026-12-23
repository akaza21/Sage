//! Keeps the cursor and scroll place of a File tab, so it comes back after a
//! folder switch or a restart.

use std::time::Duration;

use gpui::Context;
use sage_workbench_store::EditorPlace;

use super::code_tab::CodeTabView;

const RECORD_DELAY: Duration = Duration::from_millis(300);

impl CodeTabView {
    pub(super) fn restore_place(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.pending_place.take() else {
            return;
        };
        if self.pending_jump.is_some() || place == EditorPlace::default() {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(place.cursor..place.cursor, cx);
            editor.set_scroll_y_f64(place.scroll_top, cx);
        });
    }

    pub(super) fn record_place_soon(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.pending_place.is_some() || self.place_task.is_some() {
            return;
        }
        self.place_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RECORD_DELAY).await;
            let _ = this.update(cx, |view, cx| {
                view.place_task = None;
                let editor = view.editor.read(cx);
                let place = EditorPlace {
                    cursor: editor.selected_range().end,
                    scroll_top: editor.scroll_y_f64(),
                };
                view.state.update(cx, |st, cx| {
                    st.record_editor_place(&view.tab_id, place, cx);
                });
            });
        }));
    }
}

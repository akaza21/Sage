use std::time::Duration;

use gpui::{Context, Task};
use sage_workbench_store::EditorPlace;

use super::code_tab::CodeTabView;
use crate::state::WorkbenchState;

const RECORD_DELAY: Duration = Duration::from_millis(300);

pub(super) struct PlaceMemory {
    to_restore: Option<EditorPlace>,
    recording: Option<Task<()>>,
}

impl PlaceMemory {
    pub(super) fn of_tab(tab_id: &str, state: &WorkbenchState) -> Self {
        Self {
            to_restore: state.editor_place(tab_id),
            recording: None,
        }
    }
}

impl CodeTabView {
    pub(super) fn restore_place(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.place.to_restore.take() else {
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
        if self.loading || self.place.to_restore.is_some() || self.place.recording.is_some() {
            return;
        }
        self.place.recording = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RECORD_DELAY).await;
            let _ = this.update(cx, |view, cx| {
                view.place.recording = None;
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

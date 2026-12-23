use std::time::Duration;

use gpui::Context;
use sage_editor::ABSENT_FINGERPRINT;
use sage_workbench_store::EditorValue;

use super::code_document::CodeDocument;
use crate::state::{ActiveOverlay, WorkbenchState};

const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveReason {
    Asked,
    Closing,
    Auto,
}

pub(super) fn auto_save_rules(state: &WorkbenchState) -> (u64, bool) {
    let asks_to_quit = state.overlay == Some(ActiveOverlay::ConfirmQuit);
    (state.editor_settings_revision, asks_to_quit)
}

impl CodeDocument {
    pub(super) fn auto_save_soon(&mut self, cx: &mut Context<Self>) {
        self.auto_save_task = self.can_auto_save(cx).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(AUTO_SAVE_DELAY).await;
                let _ = this.update(cx, |document, cx| {
                    if document.can_auto_save(cx) && document.can_save() {
                        document.disk_sync_task = None;
                        document.save(SaveReason::Auto, cx);
                    }
                });
            })
        });
    }

    /// Nothing is saved behind the back of an open question, and a deleted file is not made again.
    fn can_auto_save(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        let option = state.editor_settings.get("files.autoSave");
        option == Some(&EditorValue::Text("afterDelay"))
            && state.overlay != Some(ActiveOverlay::ConfirmQuit)
            && self.dirty
            && !self.confirm_revert
            && !self.asked_to_close
            && self.conflict_message.is_none()
            && self
                .doc_base
                .as_ref()
                .is_some_and(|base| base.fingerprint != ABSENT_FINGERPRINT)
    }
}

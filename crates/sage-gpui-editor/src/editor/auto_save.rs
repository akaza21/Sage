use std::time::Duration;

use gpui::Context;
use sage_editor::ABSENT_FINGERPRINT;
use sage_workbench_store::EditorValue;

use super::code_document::{CodeDocument, SaveReason};
use sage_gpui_core::state::ActiveOverlay;

pub(super) const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

impl CodeDocument {
    pub(super) fn uses_after_delay_auto_save(&self, cx: &Context<Self>) -> bool {
        self.state
            .read(cx)
            .editor_option_in(&self.project_id, "files.autoSave")
            == Some(EditorValue::Text("afterDelay"))
    }
    pub(super) fn auto_save_soon(&mut self, cx: &mut Context<Self>) {
        self.auto_save_task = self.can_auto_save(cx).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(AUTO_SAVE_DELAY).await;
                let _ = this.update(cx, |document, cx| {
                    if document.can_auto_save(cx) && document.can_save() {
                        document.save(SaveReason::Auto, cx);
                    }
                });
            })
        });
    }

    /// Nothing is saved behind the back of an open question, and a deleted file is not made again.
    fn can_auto_save(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        self.uses_after_delay_auto_save(cx)
            && state.overlay != Some(ActiveOverlay::ConfirmQuit)
            && self.dirty
            && !self.confirm_revert
            && !self.asked_to_close
            && self.conflict.is_none()
            && self.unreadable.is_none()
            && self
                .doc_base
                .as_ref()
                .is_some_and(|base| base.fingerprint != ABSENT_FINGERPRINT)
    }
}

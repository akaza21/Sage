use gpui::Context;
use sage_acp_core::UnsavedArtifact;
use sage_acp_service::{ArtifactChange, ArtifactsNotice};

use crate::runtime::BackendEvent;
use crate::state::{RightPaneLens, WorkbenchState};

impl WorkbenchState {
    pub(crate) fn unsaved_artifacts(&self) -> &[UnsavedArtifact] {
        let chat_id = self.active_chat_id.as_deref();
        self.overview_artifacts.unsaved.of_chat(chat_id)
    }

    pub(in crate::state) fn is_writing_in_hidden_chat(&self, event: &BackendEvent) -> bool {
        matches!(event, BackendEvent::ArtifactsNotice(notice)
            if matches!(notice.change, ArtifactChange::Writing(_))
                && self.active_chat_id.as_deref() != Some(&notice.chat_id))
    }

    pub(super) fn apply_artifacts_notice(
        &mut self,
        notice: ArtifactsNotice,
        cx: &mut Context<Self>,
    ) {
        if let ArtifactChange::Writing(artifact) = notice.change {
            let wants_open = artifact.open;
            let is_new = self
                .overview_artifacts
                .unsaved
                .update(&notice.chat_id, artifact);
            if is_new && wants_open {
                self.auto_open_artifacts(cx);
            }
            return;
        }
        self.overview_artifacts.unsaved.end(&notice.chat_id);
        if self.overview_artifacts.requested.is_none() {
            self.overview_artifacts.unsaved.drop_ended();
        }
    }

    pub(super) fn auto_open_artifacts(&mut self, cx: &mut Context<Self>) {
        let preferences = self.runtime.settings().artifact_preferences();
        if preferences.map_or(true, |chosen| chosen.auto_open_artifacts) {
            self.prepare_right_pane_lens(RightPaneLens::Artifacts, cx);
        }
    }
}

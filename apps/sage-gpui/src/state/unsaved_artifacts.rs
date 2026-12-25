use std::collections::HashSet;

use gpui::Context;
use sage_acp_core::UnsavedArtifact;
use sage_acp_service::{ArtifactChange, ArtifactsNotice};

use super::{RightPaneLens, WorkbenchState};
use crate::runtime::BackendEvent;

#[derive(Default)]
pub(crate) struct UnsavedArtifacts {
    chat_id: String,
    shown: Vec<UnsavedArtifact>,
    ended: HashSet<String>,
}

impl UnsavedArtifacts {
    fn update(&mut self, chat_id: &str, artifact: UnsavedArtifact) -> bool {
        if self.chat_id != chat_id {
            *self = Self {
                chat_id: chat_id.to_owned(),
                ..Self::default()
            };
        }
        if self.ended.contains(&artifact.tool_call_id) {
            return false;
        }
        let same_call = |shown: &&mut UnsavedArtifact| shown.tool_call_id == artifact.tool_call_id;
        if let Some(shown) = self.shown.iter_mut().find(same_call) {
            *shown = artifact;
            return false;
        }
        self.shown.push(artifact);
        true
    }

    fn end(&mut self, chat_id: &str) {
        if self.chat_id == chat_id {
            let calls = self.shown.iter().map(|shown| shown.tool_call_id.clone());
            self.ended.extend(calls);
        }
    }

    pub(super) fn drop_ended(&mut self) {
        let ended = &self.ended;
        self.shown
            .retain(|shown| !ended.contains(&shown.tool_call_id));
    }

    pub(super) fn turn_ended(&mut self, chat_id: &str) {
        if self.chat_id == chat_id {
            *self = Self::default();
        }
    }
}

impl WorkbenchState {
    pub(crate) fn unsaved_artifacts(&self) -> &[UnsavedArtifact] {
        let unsaved = &self.overview_artifacts.unsaved;
        if self.active_chat_id.as_ref() == Some(&unsaved.chat_id) {
            &unsaved.shown
        } else {
            &[]
        }
    }

    pub(super) fn is_writing_in_hidden_chat(&self, event: &BackendEvent) -> bool {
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

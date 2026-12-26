use std::collections::HashSet;

use sage_acp_core::UnsavedArtifact;

#[derive(Default)]
pub(crate) struct UnsavedArtifacts {
    chat_id: String,
    shown: Vec<UnsavedArtifact>,
    ended: HashSet<String>,
}

impl UnsavedArtifacts {
    pub(super) fn of_chat(&self, chat_id: Option<&str>) -> &[UnsavedArtifact] {
        if chat_id == Some(&self.chat_id) {
            &self.shown
        } else {
            &[]
        }
    }

    pub(super) fn update(&mut self, chat_id: &str, artifact: UnsavedArtifact) -> bool {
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

    pub(super) fn end(&mut self, chat_id: &str) {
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

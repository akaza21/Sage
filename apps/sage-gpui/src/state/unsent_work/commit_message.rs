//! The text in each commit box. Git's own message for a merge is not kept for the next start,
//! because Git may be at another merge by then.

use gpui::Context;

use super::{COMMIT_MESSAGE, Key, Part};
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub(crate) fn commit_message(&self, root_id: &str) -> String {
        let messages = &self.async_refresh.unsent.commit_messages;
        messages
            .get(root_id)
            .map(|(_, message)| message.clone())
            .unwrap_or_default()
    }

    pub(crate) fn set_commit_message(
        &mut self,
        root_id: &str,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let messages = &mut self.async_refresh.unsent.commit_messages;
        if message.is_empty() {
            messages.remove(root_id);
        } else if let Some(project) = &self.active_project {
            messages.insert(root_id.to_owned(), (project.id.clone(), message));
        }
        self.save_unsent_work_soon(cx);
    }

    pub(crate) fn merge_message(&self, root_id: &str) -> String {
        let messages = &self.async_refresh.unsent.merge_messages;
        messages.get(root_id).cloned().unwrap_or_default()
    }

    pub(crate) fn set_merge_message(&mut self, root_id: &str, message: String) {
        let messages = &mut self.async_refresh.unsent.merge_messages;
        if message.is_empty() {
            messages.remove(root_id);
        } else {
            messages.insert(root_id.to_owned(), message);
        }
    }

    pub(super) fn typed_commit_messages(&self) -> Vec<(Key, Part<'_>)> {
        let unsent = &self.async_refresh.unsent;
        let typed = unsent
            .commit_messages
            .iter()
            .filter(|(root, (_, message))| unsent.merge_messages.get(*root) != Some(message));
        typed
            .map(|(root, (project, message))| {
                let key = (project.clone(), format!("{COMMIT_MESSAGE}{root}"));
                (key, Part::Text(message.into()))
            })
            .collect()
    }
}

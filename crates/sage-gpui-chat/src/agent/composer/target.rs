use std::borrow::Cow;

use gpui::Context;
use sage_domain::repository::{ProjectRepositoryStatus, RootRepositoryStatus};

use super::ComposerView;
use crate::agent::ChatSlot;
use sage_gpui_core::state::WorkbenchState;

pub(super) struct SlotProject {
    pub id: String,
    pub name: String,
}

pub(super) fn slot_project(s: &WorkbenchState, slot: ChatSlot) -> Option<SlotProject> {
    let (id, name) = if slot == ChatSlot::NewThread {
        let project = s.new_thread_project()?;
        (&project.id, &project.name)
    } else if s.is_active_project_private() {
        return None;
    } else {
        let project = s.active_project.as_ref()?;
        (&project.id, &project.name)
    };
    Some(SlotProject {
        id: id.clone(),
        name: name.clone(),
    })
}

pub(super) fn slot_repositories(
    s: &WorkbenchState,
    slot: ChatSlot,
) -> Cow<'_, ProjectRepositoryStatus> {
    if slot == ChatSlot::NewThread {
        Cow::Owned(s.new_thread_repositories())
    } else {
        Cow::Borrowed(&s.repositories)
    }
}

/// First top-level Git repository root in `repos` (excludes `notRepository` and child repos).
pub(crate) fn primary_git_root(repos: &ProjectRepositoryStatus) -> Option<&RootRepositoryStatus> {
    repos.roots.iter().find(|r| r.state == "repository")
}

impl ComposerView {
    pub(super) fn choose_project(&self, project_id: Option<&str>, cx: &mut Context<Self>) {
        let slot = self.slot;
        self.state.update(cx, |s, cx| match project_id {
            _ if slot == ChatSlot::NewThread => s.choose_new_thread_project(project_id, cx),
            Some(project_id) => s.attach_active_chat_to_project(project_id, cx),
            None => s.detach_to_projectless_chat(cx),
        });
    }
}

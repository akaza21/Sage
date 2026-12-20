//! Editor File / Diff tab identity, kept in step with Explorer renames and trash.

use gpui::Context;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{EditorReviewFile, EditorReviewIntent, reduce_editor_review};

use super::{ChatTurnFilter, EditorTabKind, WorkbenchState};

impl EditorTabKind {
    /// `(project_id, resource)` of a File or Diff tab; `None` for Settings.
    pub fn project_resource(&self) -> Option<(&str, &ResourceRef)> {
        match self {
            Self::File {
                project_id,
                resource,
                ..
            }
            | Self::Diff {
                project_id,
                resource,
                ..
            } => Some((project_id, resource)),
            Self::Settings => None,
        }
    }
}

/// Tab id of a `file` or `diff` tab, and its title (the resource's file name).
pub(crate) fn editor_tab_id(kind: &str, project_id: &str, res: &ResourceRef) -> (String, String) {
    let id = format!("{kind}:{project_id}:{}:{}", res.root_id, res.relative_path);
    let name = res.relative_path.rsplit('/').next().unwrap_or_default();
    (id, name.to_owned())
}

impl WorkbenchState {
    pub fn has_multiple_roots(&self) -> bool {
        self.active_project
            .as_ref()
            .is_some_and(|p| p.roots.len() > 1)
    }

    pub fn root_display_name(&self, root_id: &str) -> Option<&str> {
        self.active_project
            .as_ref()
            .and_then(|p| p.roots.iter().find(|r| r.id == root_id))
            .map(|r| r.name.as_str())
            .filter(|name| !name.is_empty())
    }

    /// Prefixes `relative_path` with `root_name/` whenever the active project has multiple roots.
    pub fn disambiguated_resource_path(&self, resource: &ResourceRef) -> String {
        if self.has_multiple_roots()
            && let Some(root_name) = self.root_display_name(&resource.root_id)
        {
            return format!("{root_name}/{}", resource.relative_path);
        }
        resource.relative_path.clone()
    }

    /// Formats an Editor File or Diff tab title, prefixing `root_name/` in multi-root projects.
    pub fn disambiguated_tab_title(&self, resource: &ResourceRef, is_diff: bool) -> String {
        let name = resource
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let base = if self.has_multiple_roots()
            && let Some(root_name) = self.root_display_name(&resource.root_id)
        {
            format!("{root_name}/{name}")
        } else {
            name.to_owned()
        };
        if is_diff {
            format!("{base} (Diff)")
        } else {
            base
        }
    }

    /// Keeps an active `EditorReviewSession` in sync with chat page reloads and `TurnSettled`.
    pub fn sync_editor_review_for_chat(&mut self, chat_id: &str, advance_turn: bool) {
        let Some(current_turn_id) = self
            .editor_review
            .session
            .as_ref()
            .filter(|s| s.chat_id == chat_id)
            .map(|s| s.turn_id.clone())
        else {
            return;
        };
        let pinned_still_present = !advance_turn
            && current_turn_id.as_deref().is_some_and(|tid| {
                self.chat_pages
                    .get(chat_id)
                    .is_some_and(|l| l.page.turns.as_slice().iter().any(|t| t.id.as_str() == tid))
            });
        let (resolved_turn_id, turn_changes) = if pinned_still_present {
            let tid = current_turn_id.as_deref().unwrap_or_default();
            self.chat_edited_files_for(chat_id, ChatTurnFilter::TurnId(tid))
        } else {
            self.chat_edited_files_for(chat_id, ChatTurnFilter::LatestEditingTurn)
        };
        let (_, chat_changes) = self.chat_edited_files_for(chat_id, ChatTurnFilter::AllTurns);
        let turn_files = turn_changes
            .into_iter()
            .map(|c| EditorReviewFile::from(c.resource))
            .collect();
        let chat_files = chat_changes
            .into_iter()
            .map(|c| EditorReviewFile::from(c.resource))
            .collect();
        self.editor_review = reduce_editor_review(
            &self.editor_review,
            EditorReviewIntent::SyncFiles {
                turn_id: resolved_turn_id,
                turn_files,
                chat_files,
            },
        );
    }

    /// Whether the File tab for `resource` holds unsaved edits (rename and trash refuse then).
    pub fn has_dirty_editor_tab(&self, project_id: &str, resource: &ResourceRef) -> bool {
        self.editor_tabs.iter().any(|t| {
            matches!(t.kind, EditorTabKind::File { dirty: true, .. })
                && t.kind.project_resource() == Some((project_id, resource))
        })
    }

    /// Closes the File and Diff tabs of a resource that was renamed or moved to the Trash.
    pub fn close_resource_tabs(&mut self, pid: &str, gone: &ResourceRef, cx: &mut Context<Self>) {
        let tabs = self.editor_tabs.iter();
        let gone_tabs = tabs.filter(|t| t.kind.project_resource() == Some((pid, gone)));
        let ids: Vec<String> = gone_tabs.map(|t| t.id.clone()).collect();
        ids.iter().for_each(|id| self.close_editor_tab(id, cx));
    }
}

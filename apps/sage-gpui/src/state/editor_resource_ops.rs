//! Editor File / Diff tab identity, kept in step with Explorer renames and trash.

use gpui::Context;
use sage_domain::resource::ResourceRef;

use super::{EditorTabKind, WorkbenchState};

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

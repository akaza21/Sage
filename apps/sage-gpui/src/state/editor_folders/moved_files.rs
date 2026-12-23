use gpui::Context;
use sage_domain::resource::ResourceRef;

use crate::state::editor_resource_ops::editor_tab_id;
use crate::state::{EditorTabKind, WorkbenchState};

impl WorkbenchState {
    pub(crate) fn open_file_to_type_in(&mut self, file: ResourceRef, cx: &mut Context<Self>) {
        self.open_file_tab(file, cx);
        if let Some(tab_id) = self.active_editor_tab_id.clone() {
            self.pick_editor_tab(self.active_editor_side(), tab_id, cx);
        }
    }

    pub fn follow_moved_file(
        &mut self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        let old_id = editor_tab_id("file", project_id, from).0;
        if self.has_dirty_editor_tab(project_id, to) {
            if self.every_editor_tab().any(|tab| tab.id == old_id) {
                let (from, to) = (&from.relative_path, &to.relative_path);
                let message = format!(
                    "{from} is now {to}. Its tab could not follow, because {to} is open with unsaved text."
                );
                self.push_toast(message, true);
                cx.notify();
            }
            return;
        }
        self.close_resource_tabs(project_id, to, cx);
        self.close_editor_tab(&editor_tab_id("diff", project_id, from).0, cx);
        let new_id = editor_tab_id("file", project_id, to).0;
        let new_title = self.disambiguated_tab_title(to, false);
        for tab in self.every_editor_tab_mut() {
            if let EditorTabKind::File { resource, .. } = &mut tab.kind
                && tab.id == old_id
            {
                resource.clone_from(to);
                tab.id.clone_from(&new_id);
                tab.title.clone_from(&new_title);
            }
        }
        let folders = &mut self.editor_folders;
        let other = folders.other_side.iter_mut();
        let parked = folders.parked.iter_mut();
        let sides = other.chain(parked.flat_map(|(_, tabs)| tabs.sides_mut()));
        for active in sides
            .map(|side| &mut side.active_tab_id)
            .chain([&mut self.active_editor_tab_id])
        {
            if active.as_ref() == Some(&old_id) {
                *active = Some(new_id.clone());
            }
        }
        folders.changed.insert(project_id.to_owned());
        self.save_editor_tabs_soon(cx);
        cx.notify();
    }
}

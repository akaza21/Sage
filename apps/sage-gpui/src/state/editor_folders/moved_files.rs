use std::collections::HashMap;

use gpui::Context;
use sage_domain::resource::ResourceRef;

use crate::state::editor_resource_ops::editor_tab_id;
use crate::state::{EditorTabKind, WorkbenchState};

impl WorkbenchState {
    pub(crate) fn open_files_moved_with(
        &self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
    ) -> HashMap<ResourceRef, ResourceRef> {
        self.every_editor_tab()
            .filter_map(|tab| tab.kind.project_resource())
            .filter(|(id, _)| *id == project_id)
            .filter_map(|(_, file)| Some((file.clone(), file.after_move(from, to)?)))
            .collect()
    }

    pub(crate) fn new_untitled_file(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, root_id)) = self
            .active_project
            .as_ref()
            .and_then(|project| Some((project.id.clone(), project.roots.first()?.id.clone())))
        else {
            return;
        };
        let files = (1..).map(|number| ResourceRef::untitled(root_id.clone(), number));
        let mut free = files.filter(|file| {
            let id = editor_tab_id("file", &project_id, file).0;
            self.every_editor_tab().all(|tab| tab.id != id)
        });
        if let Some(file) = free.next() {
            self.open_file_to_type_in(file, cx);
        }
    }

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
        if self.has_dirty_editor_tab(project_id, to) {
            let (from, to) = (&from.relative_path, &to.relative_path);
            let message = format!(
                "{from} is now {to}. {to} was already open with unsaved text, and its tab keeps that text."
            );
            self.push_toast(message, true);
            cx.notify();
            return;
        }
        self.close_editor_tab(&editor_tab_id("diff", project_id, from).0, cx);
        self.move_file_tabs(project_id, from, to, cx);
    }

    pub(crate) fn move_file_tabs(
        &mut self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        self.close_resource_tabs(project_id, to, cx);
        let old_id = editor_tab_id("file", project_id, from).0;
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

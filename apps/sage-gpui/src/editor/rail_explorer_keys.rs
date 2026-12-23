use gpui::{Context, Entity, KeyDownEvent};
use sage_domain::project::WorkspaceEntry;

use crate::state::WorkbenchState;

use super::rail::EditorRail;
use super::rail_explorer::ExplorerState;
use super::rail_explorer_move::folder_of;

const ROWS_PER_PAGE_KEY: usize = 10;

impl ExplorerState {
    pub(super) fn selected_entry(
        &self,
        state: &Entity<WorkbenchState>,
        cx: &Context<EditorRail>,
    ) -> Option<WorkspaceEntry> {
        let selected = self.selected_resource.as_ref()?;
        let sections = self.sections(state.read(cx)).0;
        let mut rows = sections.into_iter().flat_map(|section| section.rows);
        rows.find(|row| row.entry.resource == *selected)
            .map(|row| row.entry)
    }

    pub(super) fn press_key(
        &mut self,
        state: &Entity<WorkbenchState>,
        event: &KeyDownEvent,
        cx: &mut Context<EditorRail>,
    ) -> bool {
        if event.keystroke.modifiers.modified() {
            return false;
        }
        let mut item = 0;
        let mut rows = Vec::new();
        for section in self.sections(state.read(cx)).0 {
            item += usize::from(section.title.is_some());
            for row in section.rows {
                rows.push((item, row));
                item += 1;
            }
        }
        let selected = self.selected_resource.as_ref();
        let current = rows
            .iter()
            .position(|(_, row)| Some(&row.entry.resource) == selected);
        let last = rows.len().saturating_sub(1);
        let next = match event.keystroke.key.as_str() {
            "down" => current.map_or(0, |row| row + 1),
            "up" => current.map_or(last, |row| row.saturating_sub(1)),
            "pagedown" => current.unwrap_or(0) + ROWS_PER_PAGE_KEY,
            "pageup" => current.unwrap_or(0).saturating_sub(ROWS_PER_PAGE_KEY),
            "home" => 0,
            "end" => last,
            key @ ("left" | "right" | "enter") => {
                let Some(index) = current else {
                    return false;
                };
                let row = &rows[index].1;
                let resource = row.entry.resource.clone();
                let is_folder = row.entry.kind == "directory";
                match key {
                    "enter" if !is_folder => {
                        state.update(cx, |state, cx| state.open_file_to_type_in(resource, cx));
                        return true;
                    }
                    "left" if !row.expanded => {
                        let folder = folder_of(&resource);
                        rows.iter()
                            .position(|(_, row)| row.entry.resource == folder)
                            .unwrap_or(index)
                    }
                    "right" if row.expanded => index + 1,
                    "right" if !is_folder => return true,
                    _ => {
                        self.toggle_dir(state, resource.root_id, resource.relative_path, cx);
                        return true;
                    }
                }
            }
            _ => return false,
        };
        if let Some((item, row)) = rows.get(next.min(last)) {
            self.selected_resource = Some(row.entry.resource.clone());
            self.scroll.scroll_to_item(*item);
            cx.notify();
        }
        true
    }
}

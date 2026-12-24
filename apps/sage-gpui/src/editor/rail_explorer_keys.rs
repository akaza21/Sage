use gpui::{Context, Entity, KeyDownEvent, ScrollStrategy, Window};
use sage_domain::project::WorkspaceEntry;

use crate::state::WorkbenchState;

use super::rail::EditorRail;
use super::rail_explorer::ExplorerState;
use super::rail_explorer_move::folder_of;
use super::rail_explorer_view::ExplorerRow;

const ROWS_PER_PAGE_KEY: usize = 10;

impl EditorRail {
    pub(super) fn focus_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.explorer.focus, cx);
        if self.explorer.selected_entry(&self.state, cx).is_none() {
            self.reveal_active_file(cx);
        }
        self.explorer.files_open = true;
        if self.explorer.selected_resource.is_none() {
            let rows = self.explorer.rows(self.state.read(cx)).into_iter();
            let first = rows.filter_map(ExplorerRow::into_entry).next();
            self.explorer.selected_resource = first.map(|row| row.entry.resource);
        }
        cx.notify();
    }
}

impl ExplorerState {
    pub(super) fn selected_entry(
        &self,
        state: &Entity<WorkbenchState>,
        cx: &Context<EditorRail>,
    ) -> Option<WorkspaceEntry> {
        let selected = self.selected_resource.as_ref()?;
        let rows = self.rows(state.read(cx)).into_iter();
        rows.filter_map(ExplorerRow::into_entry)
            .map(|row| row.entry)
            .find(|entry| entry.resource == *selected)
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
        let rows = self.rows(state.read(cx)).into_iter().enumerate();
        let rows = rows.filter_map(|(item, row)| Some((item, row.into_entry()?)));
        let rows: Vec<_> = rows.collect();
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
            if next >= last {
                self.scroll.scroll_to_bottom();
            } else {
                self.scroll.scroll_to_item(*item, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
        true
    }
}

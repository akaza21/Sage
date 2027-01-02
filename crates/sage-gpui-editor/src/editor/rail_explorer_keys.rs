use gpui::{Context, Entity, KeyDownEvent, ScrollStrategy, Window, point, px};
use sage_domain::project::WorkspaceEntry;

use sage_gpui_core::file_actions::{FileMenu, MenuTarget};
use sage_gpui_core::state::WorkbenchState;

use super::rail::{EditorRail, EditorRailEvent};
use super::rail_explorer::{ExplorerRow, ExplorerState};
use super::rail_explorer_move::{folder_of, top_folder};
use super::rail_rows::ROW_HEIGHT;

const ROWS_PER_PAGE_KEY: usize = 10;

impl EditorRail {
    pub(super) fn focus_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.explorer.focus, cx);
        if self.explorer.selected_entry(&self.state, cx).is_none() {
            self.reveal_active_file(cx);
        }
        self.explorer.files_open = true;
        if self.explorer.selected_resource.is_none() {
            let rows = self.explorer.rows(self.state.read(cx));
            let first = rows.iter().filter_map(ExplorerRow::as_entry).next();
            self.explorer.selected_resource = first.map(|row| row.entry.resource.clone());
        }
        cx.notify();
    }

    pub(super) fn open_menu_of_selected(&mut self, cx: &mut Context<Self>) {
        let rows = self.explorer.rows(self.state.read(cx));
        let selected = self.explorer.selected_resource.as_ref();
        let entry_at = |(at, row): (usize, &ExplorerRow)| {
            let entry = &row.as_entry()?.entry;
            (Some(&entry.resource) == selected)
                .then(|| (at + 1, entry.resource.clone(), entry.kind == "directory"))
        };
        let first_root = || {
            let project = self.state.read(cx).active_project.as_ref()?;
            Some((0, top_folder(&project.roots.first()?.id), true))
        };
        let picked = rows.iter().enumerate().find_map(entry_at);
        let Some((rows_above, resource, is_dir)) = picked.or_else(first_root) else {
            return;
        };
        self.explorer.selected_resource = (rows_above > 0).then(|| resource.clone());
        let list = self.explorer.scroll.0.borrow().base_handle.clone();
        let bounds = list.bounds();
        let below_row = bounds.top() + list.offset().y + px(rows_above as f32 * ROW_HEIGHT);
        let y = below_row.clamp(bounds.top(), bounds.bottom());
        cx.emit(EditorRailEvent::OpenFileMenu(FileMenu {
            target: MenuTarget::TreeEntry { resource, is_dir },
            position: point(bounds.left() + px(ROW_HEIGHT), y),
        }));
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
        let rows = self.rows(state.read(cx));
        rows.iter()
            .filter_map(ExplorerRow::as_entry)
            .find(|row| row.entry.resource == *selected)
            .map(|row| row.entry.clone())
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
        let cached = self.rows(state.read(cx));
        let rows: Vec<_> = cached
            .iter()
            .enumerate()
            .filter_map(|(item, row)| Some((item, row.as_entry()?)))
            .collect();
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
                        let res_root = resource.root_id;
                        let res_rel = resource.relative_path;
                        drop(rows);
                        drop(cached);
                        self.toggle_dir(state, res_root, res_rel, cx);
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

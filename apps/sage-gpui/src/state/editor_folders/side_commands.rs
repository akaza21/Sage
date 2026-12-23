use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;

use super::sides::{EVEN_SHARE, EditorSideAt, TabLanding, exists_once};
use crate::state::WorkbenchState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideCommand {
    SplitRight,
    MoveTabRight,
    MoveTabLeft,
    MoveTabForward,
    MoveTabBack,
    FocusOther,
    EvenWidths,
    Join,
}

impl WorkbenchState {
    pub fn can_run_side_command(&self, command: SideCommand) -> bool {
        let tabs = &self.editor_tabs;
        let index = self.active_tab_index();
        let two = self.has_two_editor_sides();
        let right = self.editor_folders.right_is_active;
        self.window_mode == WorkbenchWindowMode::Editor
            && match command {
                SideCommand::SplitRight => {
                    !two && index.is_some_and(|i| tabs.len() > 1 || !exists_once(&tabs[i]))
                }
                SideCommand::MoveTabRight => index.is_some() && !right && (two || tabs.len() > 1),
                SideCommand::MoveTabLeft => index.is_some() && (right || !two && tabs.len() > 1),
                SideCommand::MoveTabForward => index.is_some_and(|i| i + 1 < tabs.len()),
                SideCommand::MoveTabBack => index.is_some_and(|i| i > 0),
                SideCommand::FocusOther | SideCommand::EvenWidths | SideCommand::Join => two,
            }
    }

    pub fn run_side_command(&mut self, command: SideCommand, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_editor_tab_id.clone() else {
            return;
        };
        if !self.can_run_side_command(command) {
            return;
        }
        self.editor_panel_fills_center = false;
        let from = self.active_editor_side();
        let index = self.active_tab_index().unwrap_or_default();
        let two = self.has_two_editor_sides();
        let toward = |at| match two {
            true => TabLanding::Side(at),
            false => TabLanding::NewSide(at),
        };
        let (landing, copy) = match command {
            SideCommand::SplitRight => (TabLanding::NewSide(EditorSideAt::Right), true),
            SideCommand::MoveTabRight => (toward(EditorSideAt::Right), false),
            SideCommand::MoveTabLeft => (toward(EditorSideAt::Left), false),
            SideCommand::MoveTabForward => (
                TabLanding::Strip {
                    at: from,
                    index: index + 2,
                },
                false,
            ),
            SideCommand::MoveTabBack => (
                TabLanding::Strip {
                    at: from,
                    index: index - 1,
                },
                false,
            ),
            SideCommand::FocusOther => {
                self.swap_editor_sides();
                return self.finish_side_change(cx);
            }
            SideCommand::EvenWidths => {
                self.editor_folders.left_share = EVEN_SHARE;
                return cx.notify();
            }
            SideCommand::Join => return self.join_editor_sides(cx),
        };
        self.move_editor_tab(from, &tab_id, landing, copy, cx);
    }
}

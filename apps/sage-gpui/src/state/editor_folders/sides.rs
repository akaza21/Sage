//! The two sides of the Editor. Only the user splits, moves or joins them. The active side is in
//! `WorkbenchState::editor_tabs`; the other one waits in `EditorFolders::other_side`.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;

use super::{EditorSide, FolderTabs, close_tab_in};
use crate::state::{EditorTab, EditorTabKind, MAX_EDITOR_TABS, WorkbenchState};

pub(super) const EVEN_SHARE: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditorSideAt {
    Left,
    Right,
}

impl EditorSideAt {
    pub(super) const fn active(right_is_active: bool) -> Self {
        if right_is_active {
            Self::Right
        } else {
            Self::Left
        }
    }

    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShownEditorSide {
    pub at: EditorSideAt,
    pub is_active: bool,
    pub tabs: Vec<EditorTab>,
    pub active_tab_id: Option<String>,
}

/// Where a moved tab lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabLanding {
    /// Before the tab at `index` of that side, as the strip shows it now.
    Strip { at: EditorSideAt, index: usize },
    Side(EditorSideAt),
    /// A second side opens there and the tabs that stay go to the opposite one.
    NewSide(EditorSideAt),
}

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

pub(super) fn drop_empty_side(
    tabs: &mut Vec<EditorTab>,
    active_tab_id: &mut Option<String>,
    other_side: &mut Option<EditorSide>,
    right_is_active: &mut bool,
) {
    let Some(other) = other_side else {
        return;
    };
    if tabs.is_empty() {
        *tabs = std::mem::take(&mut other.tabs);
        *active_tab_id = other.active_tab_id.take();
    } else if !other.tabs.is_empty() {
        return;
    }
    *other_side = None;
    *right_is_active = false;
}

fn exists_once(tab: &EditorTab) -> bool {
    matches!(tab.kind, EditorTabKind::Settings)
}

impl FolderTabs {
    pub(super) fn drop_empty_side(&mut self) {
        drop_empty_side(
            &mut self.active_side.tabs,
            &mut self.active_side.active_tab_id,
            &mut self.other_side,
            &mut self.right_is_active,
        );
    }

    fn tabs_by_side(&self) -> impl Iterator<Item = (EditorSideAt, &EditorTab)> {
        let active = EditorSideAt::active(self.right_is_active);
        let sides = [active, active.other()].into_iter().zip(self.sides());
        sides.flat_map(|(at, side)| side.tabs.iter().map(move |tab| (at, tab)))
    }

    fn tabs_by_side_mut(&mut self) -> impl Iterator<Item = (EditorSideAt, &mut EditorTab)> {
        let active = EditorSideAt::active(self.right_is_active);
        let sides = [active, active.other()].into_iter().zip(self.sides_mut());
        sides.flat_map(|(at, side)| side.tabs.iter_mut().map(move |tab| (at, tab)))
    }
}

impl WorkbenchState {
    pub const fn active_editor_side(&self) -> EditorSideAt {
        EditorSideAt::active(self.editor_folders.right_is_active)
    }

    pub const fn has_two_editor_sides(&self) -> bool {
        self.editor_folders.other_side.is_some()
    }

    pub const fn left_editor_share(&self) -> f32 {
        self.editor_folders.left_share
    }

    pub(crate) const fn set_left_editor_share(&mut self, share: f32) {
        self.editor_folders.left_share = share;
    }

    /// Without room for both sides, only the active one is drawn.
    pub fn draws_both_editor_sides(&self) -> bool {
        self.has_two_editor_sides() && self.editor_folders.both_fit
    }

    pub(crate) const fn set_both_editor_sides_fit(&mut self, fit: bool) {
        self.editor_folders.both_fit = fit;
    }

    /// Changes each time the keyboard has to go to the active side.
    pub(crate) const fn editor_focus_requests(&self) -> u64 {
        self.editor_folders.focus_requests
    }

    /// The sides of the shown folder from left to right.
    pub fn shown_editor_sides(&self) -> Vec<ShownEditorSide> {
        let at = self.active_editor_side();
        let mut sides = vec![ShownEditorSide {
            at,
            is_active: true,
            tabs: self.editor_tabs.clone(),
            active_tab_id: self.active_editor_tab_id.clone(),
        }];
        if let Some(other) = &self.editor_folders.other_side {
            let left = usize::from(at == EditorSideAt::Left);
            let other = ShownEditorSide {
                at: at.other(),
                is_active: false,
                tabs: other.tabs.clone(),
                active_tab_id: other.active_tab_id.clone(),
            };
            sides.insert(left, other);
        }
        sides
    }

    fn shown_editor_tabs(&self) -> impl Iterator<Item = (EditorSideAt, &EditorTab)> {
        let at = self.active_editor_side();
        let other = self.editor_folders.other_side.iter();
        let other = other.flat_map(|side| &side.tabs);
        let active = self.editor_tabs.iter().map(move |tab| (at, tab));
        active.chain(other.map(move |tab| (at.other(), tab)))
    }

    pub(super) fn every_editor_tab_by_side(
        &self,
    ) -> impl Iterator<Item = (EditorSideAt, &EditorTab)> {
        let parked = self.editor_folders.parked.iter();
        self.shown_editor_tabs()
            .chain(parked.flat_map(|(_, tabs)| tabs.tabs_by_side()))
    }

    pub(super) fn every_editor_tab_by_side_mut(
        &mut self,
    ) -> impl Iterator<Item = (EditorSideAt, &mut EditorTab)> {
        let at = self.active_editor_side();
        let folders = &mut self.editor_folders;
        let other = folders.other_side.iter_mut();
        let other = other.flat_map(|side| &mut side.tabs);
        let parked = folders.parked.iter_mut();
        let active = self.editor_tabs.iter_mut().map(move |tab| (at, tab));
        active
            .chain(other.map(move |tab| (at.other(), tab)))
            .chain(parked.flat_map(|(_, tabs)| tabs.tabs_by_side_mut()))
    }

    pub(in crate::state) fn every_editor_tab(&self) -> impl Iterator<Item = &EditorTab> {
        self.every_editor_tab_by_side().map(|(_, tab)| tab)
    }

    pub(crate) fn every_editor_tab_mut(&mut self) -> impl Iterator<Item = &mut EditorTab> {
        self.every_editor_tab_by_side_mut().map(|(_, tab)| tab)
    }

    pub fn is_editor_tab_visible(&self, tab_id: &str) -> bool {
        let other = self.editor_folders.other_side.as_ref();
        self.active_editor_tab_id.as_deref() == Some(tab_id)
            || other.is_some_and(|side| side.active_tab_id.as_deref() == Some(tab_id))
    }

    pub(crate) fn is_editor_tab_drawn(&self, at: EditorSideAt, tab_id: &str) -> bool {
        let folders = &self.editor_folders;
        let active_tab_id = if at == self.active_editor_side() {
            self.active_editor_tab_id.as_ref()
        } else {
            let other = folders.other_side.as_ref().filter(|_| folders.both_fit);
            other.and_then(|side| side.active_tab_id.as_ref())
        };
        active_tab_id.is_some_and(|id| id == tab_id)
    }

    pub(crate) fn is_open_on_both_sides(&self, tab_id: &str) -> bool {
        self.shown_editor_tabs()
            .filter(|(_, tab)| tab.id == tab_id)
            .count()
            > 1
    }

    /// Makes the side that holds `tab_id` the active one, unless the active side has it already.
    pub(in crate::state) fn use_side_of_tab(&mut self, tab_id: &str) {
        let holds = |tabs: &[EditorTab]| tabs.iter().any(|tab| tab.id == tab_id);
        let other = self.editor_folders.other_side.as_ref();
        if !holds(&self.editor_tabs) && other.is_some_and(|side| holds(&side.tabs)) {
            self.swap_editor_sides();
        }
    }

    pub fn use_editor_side(&mut self, at: EditorSideAt, cx: &mut Context<Self>) {
        if self.has_two_editor_sides() && self.active_editor_side() != at {
            self.swap_editor_sides();
            self.save_editor_tabs_soon(cx);
            cx.notify();
        }
    }

    fn swap_editor_sides(&mut self) {
        let folders = &mut self.editor_folders;
        if let Some(other) = &mut folders.other_side {
            std::mem::swap(&mut self.editor_tabs, &mut other.tabs);
            std::mem::swap(&mut self.active_editor_tab_id, &mut other.active_tab_id);
            folders.right_is_active = !folders.right_is_active;
        }
    }

    pub(super) fn drop_empty_editor_side(&mut self) {
        drop_empty_side(
            &mut self.editor_tabs,
            &mut self.active_editor_tab_id,
            &mut self.editor_folders.other_side,
            &mut self.editor_folders.right_is_active,
        );
    }

    pub(crate) fn close_tab_on_active_side(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        let active = &mut self.active_editor_tab_id;
        if close_tab_in(&mut self.editor_tabs, active, tab_id) {
            self.finish_side_change(cx);
        }
    }

    fn finish_side_change(&mut self, cx: &mut Context<Self>) {
        self.drop_empty_editor_side();
        self.editor_folders.focus_requests += 1;
        self.save_editor_tabs_soon(cx);
        cx.notify();
    }

    /// Whether `command` would change something now. Menus and the palette ask this.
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
                SideCommand::MoveTabLeft => {
                    index.is_some() && (right || !two && tabs.len() > 1)
                }
                SideCommand::MoveTabForward => index.is_some_and(|i| i + 1 < tabs.len()),
                SideCommand::MoveTabBack => index.is_some_and(|i| i > 0),
                SideCommand::FocusOther | SideCommand::EvenWidths | SideCommand::Join => two,
            }
    }

    fn active_tab_index(&self) -> Option<usize> {
        let active = self.active_editor_tab_id.as_deref()?;
        self.editor_tabs.iter().position(|tab| tab.id == active)
    }

    pub fn run_side_command(&mut self, command: SideCommand, cx: &mut Context<Self>) {
        let Some(tab_id) = self.active_editor_tab_id.clone() else {
            return;
        };
        if !self.can_run_side_command(command) {
            return;
        }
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

    /// Moves a tab, or copies it. Settings exist once and always move; the only tab of the Editor
    /// is copied when it opens a second side.
    pub fn move_editor_tab(
        &mut self,
        from: EditorSideAt,
        tab_id: &str,
        landing: TabLanding,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        let mut sides = self.shown_editor_sides();
        let Some(source) = sides.iter_mut().find(|side| side.at == from) else {
            return;
        };
        let Some(old_index) = source.tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        let tab = source.tabs[old_index].clone();
        let copy = copy && !exists_once(&tab);
        match landing {
            TabLanding::Side(at) if at == from => {}
            TabLanding::Strip { at, index } if at == from => {
                self.use_editor_side(from, cx);
                let index = index - usize::from(old_index < index);
                let tab = self.editor_tabs.remove(old_index);
                let index = index.min(self.editor_tabs.len());
                self.editor_tabs.insert(index, tab);
                self.save_editor_tabs_soon(cx);
                cx.notify();
            }
            TabLanding::Side(at) | TabLanding::Strip { at, .. } => {
                if !self.has_two_editor_sides() {
                    return;
                }
                self.use_editor_side(at, cx);
                let known = self.editor_tabs.iter().any(|open| open.id == tab.id);
                let index = match landing {
                    TabLanding::Strip { index, .. } => index,
                    _ => self.active_tab_index().map_or(0, |index| index + 1),
                };
                if !known {
                    if !self.ensure_editor_tab_slot() {
                        return cx.notify();
                    }
                    let index = index.min(self.editor_tabs.len());
                    self.editor_tabs.insert(index, tab);
                }
                self.active_editor_tab_id = Some(tab_id.to_owned());
                if !copy && let Some(other) = &mut self.editor_folders.other_side {
                    close_tab_in(&mut other.tabs, &mut other.active_tab_id, tab_id);
                }
                self.finish_side_change(cx);
            }
            TabLanding::NewSide(at) => {
                let alone = self.editor_tabs.len() == 1;
                if self.has_two_editor_sides() || alone && exists_once(&tab) {
                    return;
                }
                if !copy && !alone {
                    let active = &mut self.active_editor_tab_id;
                    close_tab_in(&mut self.editor_tabs, active, tab_id);
                }
                let stays = EditorSide {
                    tabs: std::mem::replace(&mut self.editor_tabs, vec![tab]),
                    active_tab_id: self.active_editor_tab_id.replace(tab_id.to_owned()),
                };
                self.editor_folders.other_side = Some(stays);
                self.editor_folders.right_is_active = at == EditorSideAt::Right;
                self.editor_folders.left_share = EVEN_SHARE;
                self.finish_side_change(cx);
            }
        }
    }

    fn join_editor_sides(&mut self, cx: &mut Context<Self>) {
        let mut tabs: Vec<EditorTab> = Vec::new();
        for side in self.shown_editor_sides() {
            for tab in side.tabs {
                if !tabs.iter().any(|kept| kept.id == tab.id) {
                    tabs.push(tab);
                }
            }
        }
        self.editor_tabs = tabs;
        self.editor_folders.other_side = None;
        self.editor_folders.right_is_active = false;
        while self.editor_tabs.len() > MAX_EDITOR_TABS && self.evict_editor_tab(true) {}
        self.finish_side_change(cx);
    }
}

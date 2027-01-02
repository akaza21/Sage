//! File and folder rows of the change groups, with their actions and the question before a discard.

use gpui::{AnyElement, ClickEvent, Context, Div, SharedString, Stateful, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::{IconName, h_flex};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::state::{GitStatusTone, git_status_badge_for_field};
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::{Labeled as _, fold_icon};

use super::git_rules::ExclusiveSequence;
use super::rail::{EditorRail, EditorRailEvent};
use super::rail_git::GitRailState;
use super::rail_git_tree::{
    ScmFolderNode, ScmViewMode, build_nested_folder_tree, effective_folder_collapsed,
};
use super::rail_rows::{row_icon, side_bar_row, status_letter};

pub(super) const INDENT_PER_FOLDER: f32 = 8.0;
const CHEVRON_WIDTH: f32 = 14.0;

type Cx<'a> = Context<'a, EditorRail>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChangeGroup {
    Conflicts,
    Staged,
    Changes,
}

impl ChangeGroup {
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Conflicts => "conflicts",
            Self::Staged => "staged",
            Self::Changes => "changes",
        }
    }
}

pub(super) struct ChangeRows<'a> {
    pub(super) git: &'a GitRailState,
    pub(super) root_id: &'a str,
    pub(super) group: ChangeGroup,
    pub(super) sequence: Option<ExclusiveSequence>,
    pub(super) view_mode: ScmViewMode,
    pub(super) filter_active: bool,
    pub(super) active_res: Option<&'a ResourceRef>,
    pub(super) row_with_keyboard: Option<&'a str>,
    pub(super) trash_name: &'static str,
    pub(super) palette: SagePalette,
}

impl ChangeRows<'_> {
    pub(super) fn render(&self, entries: &[&FileChange], cx: &mut Cx) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if self.view_mode == ScmViewMode::Flat {
            rows.extend(entries.iter().map(|change| self.file_row(change, 0, cx)));
        } else {
            let tree = build_nested_folder_tree(entries);
            for folder in &tree.folders {
                self.push_folder(folder, 0, &mut rows, cx);
            }
            rows.extend(
                tree.root_files
                    .iter()
                    .map(|file| self.file_row(file, 0, cx)),
            );
        }
        rows
    }

    fn push_folder(
        &self,
        folder: &ScmFolderNode<'_>,
        depth: usize,
        rows: &mut Vec<AnyElement>,
        cx: &mut Cx,
    ) {
        let key = (
            self.root_id.to_owned(),
            self.group.key(),
            folder.dir.clone(),
        );
        let chosen = self.git.folder_collapse_overrides.get(&key).copied();
        let collapsed =
            effective_folder_collapsed(folder.default_collapsed, chosen, self.filter_active);
        rows.push(self.folder_row(folder, depth, collapsed, cx));
        if !collapsed {
            for inside in &folder.subfolders {
                self.push_folder(inside, depth + 1, rows, cx);
            }
            rows.extend(
                folder
                    .files
                    .iter()
                    .map(|file| self.file_row(file, depth + 1, cx)),
            );
        }
    }

    fn points_at_actions(&self, row: &str) -> bool {
        self.git.pointed_actions.as_deref() == Some(row)
    }

    fn row_id(&self, path: &str) -> String {
        format!("scm-{}-{}:{path}", self.group.key(), self.root_id)
    }

    fn folder_row(
        &self,
        folder: &ScmFolderNode<'_>,
        depth: usize,
        collapsed: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let id = self.row_id(&format!("{}/", folder.dir));
        let folder_icon = if collapsed {
            IconName::Folder
        } else {
            IconName::FolderOpen
        };
        let (root_id, group, dir) = (
            self.root_id.to_owned(),
            self.group.key(),
            folder.dir.clone(),
        );
        let row = self
            .row_shell(&id, depth, false, cx)
            .aria_label(folder.dir.clone())
            .when(!self.points_at_actions(&id), |row| {
                row.labeled(folder.dir.clone())
            })
            .aria_expanded(!collapsed)
            .on_click(cx.listener(move |rail, _, _, cx| {
                rail.git
                    .toggle_folder(root_id.clone(), group, dir.clone(), collapsed, cx);
            }))
            .child(row_icon(fold_icon(!collapsed), self.palette))
            .child(row_icon(folder_icon, self.palette))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(folder.display_label.trim_end_matches('/').to_owned()),
            );
        self.with_actions(row, &id, &folder.all_files(), None, false, cx)
    }

    fn file_row(&self, change: &FileChange, depth: usize, cx: &mut Cx) -> AnyElement {
        let p = self.palette;
        let path = &change.resource.relative_path;
        let id = self.row_id(path);
        let selected = self.active_res == Some(&change.resource);
        let (letter, tone) = match self.group {
            ChangeGroup::Conflicts => ("!", GitStatusTone::Danger),
            ChangeGroup::Staged => git_status_badge_for_field(&change.index_status),
            ChangeGroup::Changes => git_status_badge_for_field(&change.worktree_status),
        };
        let color = tone.color(&p);
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let in_tree = self.view_mode == ScmViewMode::Tree;
        let scope = match self.group {
            ChangeGroup::Conflicts => None,
            ChangeGroup::Staged => Some(GitDiffScope::Staged),
            ChangeGroup::Changes => Some(GitDiffScope::Unstaged),
        };
        let resource = change.resource.clone();
        let edit_mark = self.git.agent_marks.of(&change.resource);
        let label = match edit_mark.and_then(|m| m.attribution.tooltip_label()) {
            Some(words) => format!("{path}. {words}"),
            None => path.clone(),
        };
        let attribution_el = edit_mark.map(|edit_mark| {
            if let Some(mixed_label) = edit_mark.attribution.badge_label() {
                h_flex()
                    .flex_shrink_0()
                    .debug_selector(|| "scm-mixed-edit-mark".to_owned())
                    .h(px(16.0))
                    .px(px(5.0))
                    .gap(px(3.0))
                    .rounded(px(4.0))
                    .bg(p.fill_soft)
                    .border_1()
                    .border_color(p.hairline)
                    .child(harness_mark(&edit_mark.mark, 10.5, &p))
                    .child(
                        div()
                            .text_size(ui_px(10.0))
                            .text_color(p.text_secondary)
                            .child(mixed_label),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_shrink_0()
                    .debug_selector(|| "scm-agent-mark".to_owned())
                    .child(harness_mark(&edit_mark.mark, 12.0, &p))
                    .into_any_element()
            }
        });
        let row = self
            .row_shell(&id, depth, selected, cx)
            .aria_label(label.clone())
            .when(!self.points_at_actions(&id), |row| row.labeled(label))
            .on_click(cx.listener(move |rail, event: &ClickEvent, _, cx| {
                let resource = resource.clone();
                if event.is_keyboard() {
                    rail.state.update(cx, |state, _| state.ask_editor_focus());
                }
                if scope.is_some() {
                    cx.emit(EditorRailEvent::OpenScopedDiff(resource, scope.clone()));
                } else {
                    rail.state
                        .update(cx, |state, cx| state.open_file_tab(resource, cx));
                }
            }))
            .when(in_tree, |row| {
                row.child(div().w(px(CHEVRON_WIDTH)).flex_shrink_0())
            })
            .child(render_file_icon(path, 14.0, &p))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .when(letter == "D", |name| name.line_through())
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_px(12.0))
                    .text_color(p.text_muted)
                    .when(!in_tree, |place| place.child(dir.to_owned())),
            )
            .children(attribution_el)
            .child(status_letter(letter, color));
        self.with_actions(row, &id, &[change], Some(&change.resource), selected, cx)
    }

    fn row_shell(&self, id: &str, depth: usize, selected: bool, cx: &mut Cx) -> Stateful<Div> {
        let row = side_bar_row(id.to_owned(), selected, self.palette)
            .group(SharedString::from(id.to_owned()))
            .relative()
            .flex_shrink_0()
            .pl(px(8.0 + depth as f32 * INDENT_PER_FOLDER))
            .pr(px(6.0))
            .gap(px(5.0));
        self.git.list.follow_keys(row, id, cx)
    }

    fn with_actions(
        &self,
        row: Stateful<Div>,
        id: &str,
        files: &[&FileChange],
        open: Option<&ResourceRef>,
        selected: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let p = self.palette;
        let group = SharedString::from(id.to_owned());
        let buttons = self.actions(id, files, open, cx).into_iter();
        let row_id = id.to_owned();
        let actions = h_flex()
            .id("actions")
            .on_hover(cx.listener(move |rail, is_pointed: &bool, _, cx| {
                let pointed = &mut rail.git.pointed_actions;
                if *is_pointed {
                    *pointed = Some(row_id.clone());
                } else if pointed.as_ref() == Some(&row_id) {
                    *pointed = None;
                }
                cx.notify();
            }))
            .absolute()
            .top_0()
            .h_full()
            .right(px(if open.is_some() { 22.0 } else { 4.0 }))
            .pl(px(4.0))
            .gap(px(2.0))
            .map(|actions| {
                if selected || self.row_with_keyboard == Some(id) {
                    actions
                        .bg(if selected {
                            p.row_selected
                        } else {
                            p.row_hover
                        })
                        .children(buttons.map(IntoElement::into_any_element))
                } else {
                    actions
                        .group_hover(group.clone(), |actions| actions.bg(p.row_hover))
                        .children(
                            buttons.map(|button| reveal(button, &group, p).into_any_element()),
                        )
                }
            });
        let row = row.child(actions);
        if self.git.confirm_discard.as_deref() != Some(id) {
            return row.into_any_element();
        }
        self.discard_question(row, id, files, cx)
    }
}

pub(super) fn reveal(button: Button, group: &SharedString, p: SagePalette) -> Button {
    button
        .opacity(0.0)
        .group_hover(group.clone(), |button| button.opacity(1.0))
        .focus_visible(move |button| button.opacity(1.0).bg(p.row_hover))
}

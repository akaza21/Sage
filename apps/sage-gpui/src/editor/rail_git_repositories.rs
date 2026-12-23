//! The Repositories section: each repository with its branches, stashes and worktrees.

use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FontWeight, Role, SharedString, Stateful, div,
    prelude::*, px, transparent_black, uniform_list,
};
use gpui_component::{Disableable as _, Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;
use sage_git::stash::Stash;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, ghost_icon_button};

use super::git_rules::{current_local_branch, has_conflicts};
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_branches::render_branch_drawer;
use super::rail_git_questions::{Question, render_question};
use super::rail_git_rows::reveal;

const ROW_HEIGHT: f32 = 22.0;
const MAX_ROWS_IN_VIEW: usize = 12;

type Cx<'a> = Context<'a, EditorRail>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RepositoryPart {
    Branches,
    Stashes,
    Worktrees,
}

#[derive(Clone, Copy)]
enum PartRow {
    Heading(RepositoryPart),
    Branch(usize),
    Stash(usize),
    NoStashes,
    Worktree(usize),
    WorktreesUnread,
    CreateWorktree,
}

impl GitRailState {
    pub(super) fn render_repository(
        &self,
        root: &RootRepositoryStatus,
        name: String,
        p: SagePalette,
        cx: &mut Cx,
    ) -> Div {
        let root_id = &root.root_id;
        let stashes = self.stashes(root_id).len();
        let mut rows = vec![PartRow::Heading(RepositoryPart::Branches)];
        if self.is_part_open(root_id, RepositoryPart::Branches) {
            rows.extend((0..root.branches.len()).map(PartRow::Branch));
        }
        rows.push(PartRow::Heading(RepositoryPart::Stashes));
        if self.is_part_open(root_id, RepositoryPart::Stashes) {
            rows.extend((0..stashes).map(PartRow::Stash));
            rows.extend((stashes == 0).then_some(PartRow::NoStashes));
        }
        rows.push(PartRow::Heading(RepositoryPart::Worktrees));
        if self.is_part_open(root_id, RepositoryPart::Worktrees) {
            rows.extend((0..self.worktrees(root_id).len()).map(PartRow::Worktree));
            rows.push(if self.worktrees_error(root_id).is_some() {
                PartRow::WorktreesUnread
            } else {
                PartRow::CreateWorktree
            });
        }
        let height = rows.len().min(MAX_ROWS_IN_VIEW) as f32 * ROW_HEIGHT;
        let shown_root = root_id.clone();
        let list = uniform_list(
            SharedString::from(format!("scm-repository-{root_id}")),
            rows.len(),
            cx.processor(move |rail, range: Range<usize>, _, cx| {
                let state = rail.state.clone();
                let roots = &state.read(cx).repositories.roots;
                let Some(root) = roots.iter().find(|root| root.root_id == shown_root) else {
                    return Vec::new();
                };
                let root = root.clone();
                let rows = rows.get(range).unwrap_or_default().iter();
                rows.map(|row| rail.git.render_part_row(*row, &root, &state, p, cx))
                    .collect()
            }),
        );
        let question = self
            .question
            .as_ref()
            .is_some_and(|(_, question)| question.is_about_repository());
        v_flex()
            .flex_shrink_0()
            .child(self.render_repository_row(root, name, p, cx))
            .child(list.h(px(height)).mx(px(4.0)))
            .when(question, |view| {
                let question = render_question(self, root, p, cx);
                view.child(div().px(px(8.0)).py(px(4.0)).children(question))
            })
    }

    fn render_part_row(
        &self,
        row: PartRow,
        root: &RootRepositoryStatus,
        state: &Entity<WorkbenchState>,
        p: SagePalette,
        cx: &mut Cx,
    ) -> AnyElement {
        match row {
            PartRow::Heading(part) => Some(self.part_heading(part, root, p, cx).into_any_element()),
            PartRow::Branch(index) => root
                .branches
                .get(index)
                .map(|branch| self.branch_row(branch, root, p, cx).into_any_element()),
            PartRow::Stash(index) => self
                .stashes(&root.root_id)
                .get(index)
                .map(|stash| self.stash_row(stash, root, p, cx).into_any_element()),
            PartRow::NoStashes => Some(
                div()
                    .pl(px(40.0))
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child("No stashes")
                    .into_any_element(),
            ),
            PartRow::Worktree(index) => self
                .worktrees(&root.root_id)
                .get(index)
                .map(|shown| self.worktree_row(shown, root, state, p, cx)),
            PartRow::WorktreesUnread => Some(self.unread_worktrees_row(root, p, cx)),
            PartRow::CreateWorktree => Some(self.create_worktree_row(root, p, cx)),
        }
        .unwrap_or_else(|| div().into_any_element())
    }

    fn part_heading(
        &self,
        part: RepositoryPart,
        root: &RootRepositoryStatus,
        p: SagePalette,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let root_id = root.root_id.clone();
        let open = self.is_part_open(&root_id, part);
        let (title, icon, count, cut) = match part {
            RepositoryPart::Branches => (
                "Branches",
                AssetIcon::GitBranch,
                root.branches.len(),
                root.branches_truncated,
            ),
            RepositoryPart::Stashes => (
                "Stashes",
                AssetIcon::Archive,
                self.stashes(&root_id).len(),
                self.stashes_are_cut(&root_id),
            ),
            RepositoryPart::Worktrees => (
                "Worktrees",
                AssetIcon::FolderGit2,
                self.worktrees(&root_id).len(),
                false,
            ),
        };
        let group = SharedString::from(format!("scm-part-{title}-{root_id}"));
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let stash = (part == RepositoryPart::Stashes).then(|| {
            let (root_id, id) = (root_id.clone(), format!("scm-stash-{root_id}"));
            let button = ghost_icon_button(id, IconName::Plus, "Stash Changes…")
                .debug_selector(|| "scm-stash".to_owned())
                .disabled(self.busy || root.changes.is_empty() || has_conflicts(root))
                .on_click(cx.listener(move |rail, _, window, cx| {
                    cx.stop_propagation();
                    rail.git.ask_to_stash(root_id.clone(), window, cx);
                }));
            reveal(button, &group, p)
        });
        row_shell(group.clone(), 16.0, p)
            .debug_selector(move || format!("scm-part-{title}"))
            .role(Role::Button)
            .aria_label(title)
            .aria_expanded(open)
            .on_click(cx.listener(move |rail, _, _, cx| {
                let key = (root_id.clone(), part);
                if !rail.git.open_parts.remove(&key) {
                    rail.git.open_parts.insert(key);
                    if part == RepositoryPart::Worktrees {
                        rail.git.load_worktrees(&rail.state, cx);
                    }
                }
                cx.notify();
            }))
            .child(row_icon(Icon::new(chevron), p))
            .child(row_icon(Icon::new(icon), p))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(stash)
            .child(
                div()
                    .flex_shrink_0()
                    .min_w(px(18.0))
                    .h(px(18.0))
                    .px(px(5.0))
                    .rounded(px(9.0))
                    .bg(p.row_selected)
                    .text_center()
                    .text_size(px(10.0))
                    .line_height(px(18.0))
                    .child(format!("{count}{}", if cut { "+" } else { "" })),
            )
    }

    fn branch_row(
        &self,
        branch: &str,
        root: &RootRepositoryStatus,
        p: SagePalette,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let root_id = root.root_id.clone();
        let is_current = current_local_branch(root.branch.as_deref()) == Some(branch);
        let has_changes = !root.changes.is_empty() || root.changes_overflowed;
        let icon = if is_current {
            Icon::new(IconName::Check)
        } else {
            Icon::new(AssetIcon::GitBranch)
        };
        let name = branch.to_owned();
        let id = format!("scm-branch-{root_id}:{branch}");
        row_shell(id.into(), 40.0, p)
            .labeled(branch.to_owned())
            .when(!is_current && !self.busy, |row| {
                row.on_click(cx.listener(move |rail, _, _, cx| {
                    let (root_id, name) = (root_id.clone(), name.clone());
                    if has_changes {
                        rail.git.question = Some((root_id, Question::Switch(name)));
                        cx.notify();
                    } else {
                        rail.git.checkout_branch(&rail.state, root_id, name, cx);
                    }
                }))
            })
            .child(row_icon(icon, p))
            .child(div().flex_1().min_w_0().truncate().child(branch.to_owned()))
    }

    fn stash_row(
        &self,
        stash: &Stash,
        root: &RootRepositoryStatus,
        p: SagePalette,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let id = SharedString::from(format!("scm-stash-{}:{}", root.root_id, stash.oid));
        let on_click = |action: fn(&mut EditorRail, String, Stash, &mut Cx)| {
            let (root_id, stash) = (root.root_id.clone(), stash.clone());
            cx.listener(move |rail, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if event.click_count() <= 1 && rail.git.just_changed.is_none() {
                    action(rail, root_id.clone(), stash.clone(), cx);
                }
            })
        };
        let button = |name: &'static str, icon: Icon, label| {
            let button = ghost_icon_button(format!("{id}-{name}"), icon, label)
                .debug_selector(move || format!("scm-stash-{name}"))
                .disabled(self.busy);
            reveal(button, &id, p)
        };
        let apply = button("apply", AssetIcon::ArchiveRestore.into(), "Apply and Keep");
        let drop = button("drop", IconName::Delete.into(), "Drop Stash…");
        row_shell(id.clone(), 40.0, p)
            .debug_selector(|| "scm-stash-row".to_owned())
            .labeled(format!("Pop “{}”", stash.message))
            .on_click(on_click(|rail, root_id, stash, cx| {
                rail.git
                    .restore_stash(&rail.state, root_id, stash.oid, false, cx);
            }))
            .child(row_icon(Icon::new(AssetIcon::Archive), p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(stash.message.clone()),
            )
            .child(apply.on_click(on_click(|rail, root_id, stash, cx| {
                rail.git
                    .restore_stash(&rail.state, root_id, stash.oid, true, cx);
            })))
            .child(drop.on_click(on_click(|rail, root_id, stash, cx| {
                rail.git.question = Some((root_id, Question::DropStash(stash)));
                cx.notify();
            })))
    }

    fn render_repository_row(
        &self,
        root: &RootRepositoryStatus,
        name: String,
        p: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> Div {
        let root_id = root.root_id.clone();
        let branch = root.branch.as_deref().unwrap_or("detached");
        let label = match (root.ahead, root.behind) {
            (0, 0) => branch.to_owned(),
            (ahead, 0) => format!("{branch} {ahead}↑"),
            (0, behind) => format!("{branch} {behind}↓"),
            (ahead, behind) => format!("{branch} {behind}↓ {ahead}↑"),
        };
        let open = self.branch_picker_root.as_ref() == Some(&root_id);
        let pill = h_flex()
            .id(SharedString::from(format!("scm-branch-chip-{root_id}")))
            .debug_selector(|| "scm-branch-chip".to_owned())
            .labeled(format!("{branch}, switch branch"))
            .h(px(18.0))
            .max_w(px(160.0))
            .min_w_0()
            .px(px(7.0))
            .gap(px(4.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(p.accent_surface)
            .bg(p.accent_surface)
            .text_color(p.accent_text)
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .tab_index(0)
            .focus_visible(move |pill| pill.border_color(p.accent))
            .cursor_pointer()
            .on_click(cx.listener(move |rail, _, window, cx| {
                rail.git.toggle_branch_picker(root_id.clone(), window, cx);
            }))
            .child(Icon::new(AssetIcon::GitBranch).size(px(11.0)))
            .child(div().min_w_0().truncate().child(label));
        h_flex()
            .relative()
            .h(px(22.0))
            .flex_shrink_0()
            .mx(px(4.0))
            .px(px(8.0))
            .gap(px(5.0))
            .text_size(px(13.0))
            .child(
                Icon::new(AssetIcon::FolderGit2)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(p.text_secondary),
            )
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(pill)
            .when(open, |row| {
                row.child(render_branch_drawer(self, root, p, cx))
            })
    }
}

pub(super) fn row_icon(icon: Icon, p: SagePalette) -> Icon {
    icon.size(px(14.0))
        .flex_shrink_0()
        .text_color(p.text_secondary)
}

pub(super) fn row_shell(id: SharedString, indent: f32, p: SagePalette) -> Stateful<Div> {
    h_flex()
        .id(id.clone())
        .group(id)
        .h(px(ROW_HEIGHT))
        .w_full()
        .pl(px(indent))
        .pr(px(4.0))
        .gap(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(transparent_black())
        .text_size(px(13.0))
        .tab_index(0)
        .focus_visible(move |row| row.border_color(p.accent))
        .cursor_pointer()
        .hover(move |row| row.bg(p.row_hover))
}

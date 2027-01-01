//! The Repositories section: each repository with its branches, stashes and worktrees.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, SharedString, Stateful, div, prelude::*, px,
    uniform_list,
};
use gpui_component::{Disableable as _, Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;
use sage_git::stash::Stash;

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::fold_icon;
use sage_gpui_core::ui::{Labeled as _, first_click, panel_icon_button};

use super::git_rules::{current_local_branch, has_conflicts};
use super::rail::EditorRail;
use super::rail_git::{GitRailState, repository};
use super::rail_git_questions::{Question, render_question};
use super::rail_git_rows::reveal;
use super::rail_rows::{ROW_HEIGHT, count_pill, row_icon, side_bar_row};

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
                let Some(root) = repository(state.read(cx), &shown_root).cloned() else {
                    return Vec::new();
                };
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
            PartRow::Heading(part) => Some(self.part_heading(part, root, p, cx)),
            PartRow::Branch(index) => root
                .branches
                .get(index)
                .map(|branch| self.branch_row(branch, root, p, cx)),
            PartRow::Stash(index) => self
                .stashes(&root.root_id)
                .get(index)
                .map(|stash| self.stash_row(stash, root, p, cx)),
            PartRow::NoStashes => {
                let note = div()
                    .id("scm-no-stashes")
                    .pl(px(40.0))
                    .text_size(ui_px(13.0));
                Some(note.text_color(p.text_muted).child("No stashes"))
            }
            PartRow::Worktree(index) => self
                .worktrees(&root.root_id)
                .get(index)
                .map(|shown| self.worktree_row(shown, root, state, p, cx)),
            PartRow::WorktreesUnread => Some(self.unread_worktrees_row(root, p, cx)),
            PartRow::CreateWorktree => Some(self.create_worktree_row(root, p, cx)),
        }
        .map_or_else(|| div().into_any_element(), IntoElement::into_any_element)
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
        let stash = (part == RepositoryPart::Stashes).then(|| {
            let (root_id, id) = (root_id.clone(), format!("scm-stash-{root_id}"));
            let button = panel_icon_button(id, IconName::Plus, "Stash Changes…")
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
            .aria_label(title)
            .aria_expanded(open)
            .on_click(cx.listener(move |rail, _, _, cx| {
                let key = (root_id.clone(), part);
                if !rail.git.open_parts.remove(&key) {
                    rail.git.open_parts.insert(key);
                    match part {
                        RepositoryPart::Stashes => rail.sync_git_rail_sections(cx),
                        RepositoryPart::Worktrees => rail.load_worktrees(cx),
                        RepositoryPart::Branches => {}
                    }
                }
                cx.notify();
            }))
            .child(row_icon(fold_icon(open), p))
            .child(row_icon(icon, p))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(stash)
            .child(count_pill(
                format!("{count}{}", if cut { "+" } else { "" }),
                p,
            ))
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
                row.on_click(first_click(cx.listener(move |rail, _, _, cx| {
                    let (root_id, name) = (root_id.clone(), name.clone());
                    rail.switch_branch(root_id, name, cx);
                })))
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
            first_click(cx.listener(move |rail, _, _, cx| {
                cx.stop_propagation();
                action(rail, root_id.clone(), stash.clone(), cx);
            }))
        };
        let button = |name: &'static str, icon: Icon, label| {
            let button = panel_icon_button(format!("{id}-{name}"), icon, label)
                .debug_selector(move || format!("scm-stash-{name}"))
                .disabled(self.busy);
            reveal(button, &id, p)
        };
        let apply = button("apply", AssetIcon::ArchiveRestore.into(), "Apply and Keep");
        let drop = button("drop", AssetIcon::Trash.into(), "Drop Stash…");
        row_shell(id.clone(), 40.0, p)
            .debug_selector(|| "scm-stash-row".to_owned())
            .labeled(format!("Pop “{}”", stash.message))
            .on_click(on_click(|rail, root_id, stash, cx| {
                rail.restore_stash(root_id, stash.oid, false, cx);
            }))
            .child(row_icon(AssetIcon::Archive, p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(stash.message.clone()),
            )
            .child(apply.on_click(on_click(|rail, root_id, stash, cx| {
                rail.restore_stash(root_id, stash.oid, true, cx);
            })))
            .child(drop.on_click(on_click(|rail, root_id, stash, cx| {
                rail.git.ask(root_id, Question::DropStash(stash), cx);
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
            .text_size(ui_px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .tab_index(0)
            .focus_visible(move |pill| pill.border_color(p.accent))
            .cursor_pointer()
            .on_click(cx.listener(move |rail, _, _, cx| {
                let root_id = root_id.clone();
                rail.state
                    .update(cx, |state, cx| state.pick_branch(root_id, cx));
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
            .text_size(ui_px(13.0))
            .child(row_icon(AssetIcon::FolderGit2, p))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(pill)
    }
}

pub(super) fn row_shell(id: SharedString, indent: f32, p: SagePalette) -> Stateful<Div> {
    side_bar_row(id.to_string(), false, p)
        .group(id)
        .pl(px(indent))
        .pr(px(4.0))
        .gap(px(5.0))
}

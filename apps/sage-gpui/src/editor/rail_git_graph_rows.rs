use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, SharedString, Stateful, div,
    prelude::*, px, transparent_black,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;
use sage_domain::repository::FileChange;
use sage_git::commit_graph::GraphCommit;
use sage_workbench_store::CommittedChange;

use crate::agent::format_relative_age;
use crate::file_icons::render_file_icon;
use crate::state::{Comparison, committed_tab_id, git_status_badge_for_field};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

use super::git_rules::current_local_branch;
use super::rail_git_graph::{CommitGraph, GraphMenu, GraphRow, ROW_HEIGHT};

type Cx<'a> = Context<'a, CommitGraph>;

struct Look {
    branch: Option<String>,
    upstream: Option<String>,
    open_tab: Option<String>,
    palette: SagePalette,
}

impl CommitGraph {
    pub(super) fn render_rows(&mut self, rows: Range<usize>, cx: &mut Cx) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let root = self.root(cx);
        let look = Look {
            branch: root
                .and_then(|root| current_local_branch(root.branch.as_deref()))
                .map(str::to_owned),
            upstream: root.and_then(|root| root.upstream.clone()),
            open_tab: state.active_editor_tab_id.clone(),
            palette: state.palette(),
        };
        rows.map(|index| match self.row(index) {
            GraphRow::Commit(at) => self.commit_row(at, &look, cx),
            GraphRow::BelowCommit(at) => self.row_below_commit(at, &look, cx),
            GraphRow::End => {
                self.read_more(cx);
                self.end_row(&look, cx)
            }
        })
        .collect()
    }

    fn commit_row(&self, at: usize, look: &Look, cx: &mut Cx) -> AnyElement {
        let p = look.palette;
        let listed = &self.commits[at];
        let commit = &listed.commit;
        let is_shown = self.shown.as_ref().is_some_and(|shown| shown.at == at);
        let age = (commit.authored_at > 0)
            .then(|| format_relative_age(Some(commit.authored_at * 1_000), now_millis()));
        let by = [Some(commit.author.clone()), age].into_iter().flatten();
        let by = by.collect::<Vec<_>>().join(", ");
        let refs = commit
            .refs
            .iter()
            .map(|name| format!("\n{}", ref_name(name)));
        let tip = format!(
            "{}\n{by}\n{}{}",
            commit.subject,
            commit.oid,
            refs.collect::<String>()
        );
        let (oid, for_menu) = (commit.oid.clone(), commit.oid.clone());
        row(format!("graph-commit-{oid}"), is_shown, p)
            .aria_label(commit.subject.clone())
            .aria_expanded(is_shown)
            .pr(px(6.0))
            .gap(px(2.0))
            .when(self.menu.is_none(), |row| {
                row.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_commit(&oid, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.menu = Some((GraphMenu::Commit(for_menu.clone()), event.position));
                    cx.notify();
                }),
            )
            .child(listed.lanes.render(p))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex_wrap()
                    .overflow_hidden()
                    .gap_x(px(4.0))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .line_height(px(ROW_HEIGHT - 2.0))
                            .when(commit.is_head, |text| {
                                text.font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(commit.subject.clone()),
                    )
                    .child(small(commit.author.clone(), p).line_height(px(ROW_HEIGHT - 2.0))),
            )
            .children(pills(commit, look))
            .into_any_element()
    }

    fn row_below_commit(&self, below: usize, look: &Look, cx: &mut Cx) -> AnyElement {
        let p = look.palette;
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let note = match &shown.files {
            None => "Loading files…".into(),
            Some(Err(problem)) => format!("{problem}. Close and open the commit to try again."),
            Some(Ok((files, _))) => match files.get(below) {
                Some(file) => return self.file_row(&shown.oid, file, look, cx),
                None if files.is_empty() => "This commit changed no files.".into(),
                None => format!("Only the first {} files are listed.", files.len()),
            },
        };
        note_row(note, p).pl(px(44.0)).into_any_element()
    }

    fn file_row(&self, oid: &str, file: &FileChange, look: &Look, cx: &mut Cx) -> AnyElement {
        let p = look.palette;
        let path = &file.resource.relative_path;
        let (letter, tone) = git_status_badge_for_field(&file.worktree_status);
        let project_id = self.repository.as_ref().map(|it| it.project_id.clone());
        let project_id = project_id.unwrap_or_default();
        let commit = CommittedChange::Commit(oid.to_owned());
        let tab_id = committed_tab_id(&commit, &project_id, &file.resource);
        let is_open = look.open_tab.as_ref() == Some(&tab_id);
        let resource = file.resource.clone();
        changed_file_row(format!("graph-file-{path}"), path, is_open, p)
            .labeled(path.clone())
            .pl(px(44.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                let (project_id, resource) = (project_id.clone(), resource.clone());
                this.state.update(cx, |state, cx| {
                    let compared = Some(Comparison::Committed(commit.clone()));
                    state.open_changes_tab(project_id, resource, compared, cx);
                });
            }))
            .child(
                div()
                    .w(px(14.0))
                    .flex_shrink_0()
                    .text_center()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone.color(&p))
                    .child(letter),
            )
            .into_any_element()
    }

    fn end_row(&self, look: &Look, cx: &mut Cx) -> AnyElement {
        let p = look.palette;
        if let Some(problem) = &self.problem {
            return row("graph-try-again".into(), false, p)
                .labeled(format!("{problem}. Try again."))
                .px(px(8.0))
                .text_color(p.danger)
                .on_click(cx.listener(|this, _, _, cx| this.look_for_news(true, cx)))
                .child(div().min_w_0().truncate().child(problem.clone()))
                .child(div().flex_shrink_0().pl(px(6.0)).child("Try again"))
                .into_any_element();
        }
        let note = if self.is_full() {
            format!("Only the newest {} commits are listed.", self.commits.len())
        } else {
            "Loading more commits…".into()
        };
        note_row(note, p).px(px(8.0)).into_any_element()
    }
}

pub(super) fn row(id: String, is_selected: bool, p: SagePalette) -> Stateful<Div> {
    let selector = id.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(gpui::Role::Button)
        .h(px(ROW_HEIGHT))
        .w_full()
        .rounded(px(4.0))
        .border_1()
        .border_color(transparent_black())
        .tab_index(0)
        .focus_visible(move |row| row.border_color(p.accent))
        .cursor_pointer()
        .text_size(px(13.0))
        .map(|row| {
            if is_selected {
                row.bg(p.row_selected)
            } else {
                row.hover(move |row| row.bg(p.row_hover))
            }
        })
}

/// The icon, name and folder of a changed file. Callers add what follows them.
pub(super) fn changed_file_row(
    id: String,
    path: &str,
    is_open: bool,
    p: SagePalette,
) -> Stateful<Div> {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    row(id, is_open, p)
        .pr(px(6.0))
        .gap(px(5.0))
        .child(render_file_icon(path, 14.0, &p))
        .child(div().min_w_0().truncate().child(name.to_owned()))
        .child(small(folder.to_owned(), p).flex_1())
}

pub(super) fn note_row(note: String, p: SagePalette) -> Div {
    h_flex().h(px(ROW_HEIGHT)).w_full().child(small(note, p))
}

pub(super) fn small(text: String, p: SagePalette) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(12.0))
        .text_color(p.text_muted)
        .child(text)
}

pub(super) fn ref_name(full: &str) -> &str {
    ["refs/heads/", "refs/remotes/", "refs/tags/"]
        .iter()
        .find_map(|kind| full.strip_prefix(kind))
        .unwrap_or(full)
}

fn pills(commit: &GraphCommit, look: &Look) -> Vec<AnyElement> {
    let p = look.palette;
    let pill = |icon: AssetIcon, name: Option<String>, is_current: bool| {
        let (bg, color) = if is_current {
            (p.accent_surface, p.accent_text)
        } else {
            (p.fill_active, p.text_secondary)
        };
        h_flex()
            .h(px(18.0))
            .max_w(px(130.0))
            .flex_shrink_0()
            .px(px(if name.is_some() { 7.0 } else { 4.0 }))
            .gap(px(4.0))
            .rounded(px(9.0))
            .bg(bg)
            .text_color(color)
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .child(Icon::new(icon).size(px(11.0)).flex_shrink_0())
            .children(name.map(|name| div().min_w_0().truncate().child(name)))
            .into_any_element()
    };
    let remote = |name: &&String| name.starts_with("refs/remotes/");
    let mut own = commit.refs.iter().filter(|name| !remote(name));
    let current = look.branch.as_ref().filter(|_| commit.is_head);
    let named = match current {
        Some(branch) => Some((AssetIcon::GitBranch, branch.clone(), true)),
        None if commit.is_head => Some((AssetIcon::GitCommitHorizontal, "HEAD".into(), true)),
        None => own.next().map(|name| {
            let icon = if name.starts_with("refs/tags/") {
                AssetIcon::Tag
            } else {
                AssetIcon::GitBranch
            };
            (icon, ref_name(name).to_owned(), false)
        }),
    };
    let mut remotes = commit.refs.iter().filter(remote).map(|name| ref_name(name));
    let on_remote = remotes.find(|name| !name.ends_with("/HEAD"));
    let is_bare = named.is_some() || on_remote == look.upstream.as_deref();
    let remote_pill = on_remote.map(|name| {
        let name = (!is_bare).then(|| name.to_owned());
        pill(AssetIcon::CloudUpload, name, false)
    });
    let named = named.map(|(icon, name, is_current)| pill(icon, Some(name), is_current));
    named.into_iter().chain(remote_pill).collect()
}

//! Layout of the Source Control view: repositories, then the changes of each one.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;
use sage_workbench_store::EditorValue;

use crate::theme::SagePalette;

use super::code_tab_find_view::field;
use super::git_rules::{
    ExclusiveSequence, exclusive_sequence, partition_root_changes, root_display_labels,
};
use super::rail::{EditorRail, active_tab_resource};
use super::rail_git::GitRailState;
use super::rail_git_branches::render_branch_drawer;
use super::rail_git_chrome::{
    render_changes_header, render_discard_all_confirm, render_more_button,
    render_truncated_cap_strip,
};
use super::rail_git_commit::render_commit;
use super::rail_git_rows::{ChangeGroup, ChangeRows};
use super::rail_git_sections::render_group;
use super::rail_git_tree::{
    ScmViewMode, filter_change_refs, format_group_count, is_root_truncated, resolve_scm_view_mode,
};
use super::rail_rows::{pane_header, side_bar_title};
use crate::ui::Labeled as _;

struct RootLook<'a> {
    name: Option<&'a str>,
    view_mode: ScmViewMode,
    filter: &'a str,
    active_res: Option<&'a ResourceRef>,
    palette: SagePalette,
}

impl GitRailState {
    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        let state = rail.state.read(cx);
        let active_res = active_tab_resource(state);
        let labels = state
            .active_project
            .as_ref()
            .map(|project| root_display_labels(&project.roots))
            .unwrap_or_default();
        let roots = state.repositories.roots.clone();
        let name = |root: &RootRepositoryStatus| {
            let label = labels.get(&root.root_id);
            label.unwrap_or(&root.root_id).clone()
        };
        let changes: Vec<&FileChange> = roots.iter().flat_map(|root| &root.changes).collect();
        let default_mode = match state.editor_settings.get("scm.defaultViewMode") {
            Some(EditorValue::Text("tree")) => Some(ScmViewMode::Tree),
            Some(EditorValue::Text("list")) => Some(ScmViewMode::Flat),
            _ => None,
        };
        let view_mode = resolve_scm_view_mode(self.view_mode_override.or(default_mode), &changes);
        let filter = self.filter_input.read(cx).value().trim().to_owned();

        let mut body = v_flex().flex_1().min_h_0().pb_2();
        if roots.is_empty() {
            body = body.child(note(
                "No Git repository detected in the active project.",
                palette,
            ));
        }
        for (root_idx, root) in roots.iter().enumerate() {
            let name = (roots.len() > 1).then(|| name(root));
            let look = RootLook {
                name: name.as_deref(),
                view_mode,
                filter: &filter,
                active_res: active_res.as_ref(),
                palette,
            };
            body = body.child(self.render_root(root_idx, root, &look, window, cx));
        }
        let repositories = roots.iter().filter(|root| root.state == "repository");
        let repositories = repositories
            .map(|root| self.render_repository_row(root, name(root), palette, cx))
            .collect::<Vec<_>>();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(side_bar_title("Source Control"))
            .when(!repositories.is_empty(), |view| {
                view.child(
                    pane_header(
                        "rail-pane-repositories",
                        "Repositories",
                        self.repositories_open,
                        palette,
                    )
                    .on_click(cx.listener(|rail, _, _, cx| {
                        rail.git.repositories_open = !rail.git.repositories_open;
                        cx.notify();
                    })),
                )
                .when(self.repositories_open, |view| view.children(repositories))
                .child(
                    div()
                        .mx(px(4.0))
                        .my(px(2.0))
                        .h(px(1.0))
                        .flex_shrink_0()
                        .bg(palette.hairline),
                )
            })
            .child(render_changes_header(self, &roots, view_mode, palette, cx))
            .when(self.changes_open, |view| {
                view.when(self.filter_open, |view| {
                    let input = field(&self.filter_input, false, palette, window, cx);
                    view.child(h_flex().pl(px(12.0)).pr(px(8.0)).pb(px(4.0)).child(input))
                })
                .child(body.overflow_y_scrollbar().id("rail-git-scroll"))
            })
            .into_any_element()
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

    fn render_root(
        &self,
        root_idx: usize,
        root: &RootRepositoryStatus,
        look: &RootLook<'_>,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) -> Div {
        let p = look.palette;
        let is_repository = root.state == "repository";
        let mut section = v_flex().w_full().children(look.name.map(|name| {
            h_flex()
                .h(px(26.0))
                .pl(px(12.0))
                .pr(px(4.0))
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(name.to_owned()),
                )
                .when(is_repository, |heading| {
                    heading.child(render_more_button(self, root, p, cx))
                })
        }));
        if !is_repository {
            let message = root.message.clone();
            return section.child(note(
                message.unwrap_or_else(|| "Folder is not a Git repository.".into()),
                p,
            ));
        }
        section = section.child(render_commit(self, root_idx, root, p, window, cx));
        if self.confirm_discard_all_root.as_ref() == Some(&root.root_id) {
            section = section.child(render_discard_all_confirm(
                self,
                root_idx,
                root.root_id.clone(),
                p,
                cx,
            ));
        }
        let is_cut = is_root_truncated(root);
        if is_cut {
            section = section.child(render_truncated_cap_strip(p));
        }

        let parts = partition_root_changes(&root.changes);
        let conflicts =
            exclusive_sequence(root).map_or("Conflicts", ExclusiveSequence::conflict_group_title);
        let groups = [
            (ChangeGroup::Conflicts, conflicts, &parts.conflicts),
            (ChangeGroup::Staged, "Staged Changes", &parts.staged),
            (ChangeGroup::Changes, "Changes", &parts.unstaged),
        ];
        let last = groups.iter().rposition(|(.., files)| !files.is_empty());
        let filter_active = !look.filter.is_empty();
        let mut nothing_shown = true;
        for (index, (group, title, files)) in groups.into_iter().enumerate() {
            let shown = filter_change_refs(files, look.filter);
            if shown.is_empty() {
                continue;
            }
            nothing_shown = false;
            let is_cut = is_cut && Some(index) == last;
            let count = format_group_count(shown.len(), files.len(), is_cut, filter_active);
            let rows = ChangeRows {
                git: self,
                root_id: &root.root_id,
                group,
                view_mode: look.view_mode,
                filter_active,
                active_res: look.active_res,
                palette: p,
            };
            section = section.child(render_group(&rows, title, &shown, count, cx));
        }
        if root.changes.is_empty() {
            section.child(note("No changes.", p))
        } else if nothing_shown {
            section.child(note(
                format!("No changed files match \"{}\".", look.filter),
                p,
            ))
        } else {
            section
        }
    }
}

fn note(text: impl Into<SharedString>, p: SagePalette) -> Div {
    div()
        .px(px(12.0))
        .py(px(4.0))
        .text_size(px(12.0))
        .text_color(p.text_muted)
        .child(text.into())
}

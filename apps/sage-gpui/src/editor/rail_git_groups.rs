//! Layout of the Source Control view: repositories, then the changes of each one.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Task, Window, div, prelude::*, px};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;
use sage_workbench_store::EditorValue;

use crate::loading::loading_line;
use crate::theme::SagePalette;
use crate::ui::words;

use super::code_tab_find_view::field;
use super::git_rules::{
    ExclusiveSequence, exclusive_sequence, partition_root_changes, root_display_labels,
};
use super::rail::{EditorRail, active_tab_resource};
use super::rail_git::GitRailState;
use super::rail_git_chrome::{
    render_changes_header, render_more_button, render_truncated_cap_strip,
};
use super::rail_git_commit::render_commit;
use super::rail_git_graph_rows::small;
use super::rail_git_repositories::RepositoryPart;
use super::rail_git_rows::{ChangeGroup, ChangeRows};
use super::rail_git_sections::render_group;
use super::rail_git_tree::{
    ScmViewMode, filter_change_refs, format_group_count, is_root_truncated, resolve_scm_view_mode,
};
use super::rail_rows::{pane_header, side_bar_title};

const SCROLLBAR_WIDTH: f32 = 8.0;

const LONG_WORK: Duration = Duration::from_secs(5);
const FAILED_RETRY_BACKOFF: Duration = Duration::from_secs(10);

struct RootLook<'a> {
    name: Option<&'a str>,
    view_mode: ScmViewMode,
    filter: &'a str,
    active_res: Option<&'a ResourceRef>,
    trash_name: &'static str,
    is_remote: bool,
    palette: SagePalette,
}

impl GitRailState {
    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        self.list.begin();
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
        let default_mode = match &self.default_view_mode {
            Some(EditorValue::Text("tree")) => Some(ScmViewMode::Tree),
            Some(EditorValue::Text("list")) => Some(ScmViewMode::Flat),
            _ => None,
        };
        let view_mode = resolve_scm_view_mode(self.view_mode_override.or(default_mode), &changes);
        let filter = self.filter_input.read(cx).value().trim().to_owned();

        let mut body = v_flex().pb_2();
        if roots.is_empty() {
            body = body.child(if state.is_git_auto_refreshing() {
                loading_line("git-checking", "Checking Git status…", &palette)
                    .px(px(12.0))
                    .py(px(4.0))
            } else {
                note("No Git repository detected in the active project.", palette)
            });
        }
        for (root_idx, root) in roots.iter().enumerate() {
            let name = (roots.len() > 1).then(|| name(root));
            let look = RootLook {
                name: name.as_deref(),
                view_mode,
                filter: &filter,
                active_res: active_res.as_ref(),
                trash_name: rail.state.read(cx).trash_name(),
                is_remote: rail.state.read(cx).active_host_id().is_remote(),
                palette,
            };
            body = body.child(self.render_root(root_idx, root, &look, window, cx));
        }
        let repositories = roots.iter().filter(|root| root.state == "repository");
        let repositories = repositories
            .map(|root| self.render_repository(root, name(root), palette, cx))
            .collect::<Vec<_>>();
        v_flex()
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .child(
                side_bar_title("Source Control").when(self.takes_long, |title| {
                    let tip = "Git is still working. Keep Sage open until it is done.";
                    title.child(
                        small("Git is still working".into(), palette)
                            .id("scm-takes-long")
                            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
                    )
                }),
            )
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
                        if rail.git.repositories_open {
                            rail.sync_git_rail_sections(cx);
                        }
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
            .child(render_changes_header(
                self, &roots, view_mode, palette, window, cx,
            ))
            .when(self.changes_open, |view| {
                view.when(self.filter_open, |view| {
                    let input = field(&self.filter_input, false, palette, window, cx);
                    view.child(h_flex().pl(px(12.0)).pr(px(8.0)).pb(px(4.0)).child(input))
                })
                .child(
                    v_flex()
                        .relative()
                        .flex_grow(3.0)
                        .flex_basis(px(0.0))
                        .min_h(px(92.0))
                        .child(
                            body.id("rail-git-scroll")
                                .size_full()
                                .track_scroll(&self.list.scroll)
                                .overflow_y_scroll(),
                        )
                        .child(
                            Scrollbar::vertical(&self.list.scroll).styles(|styles| {
                                styles.track(|track| track.width(px(SCROLLBAR_WIDTH)))
                            }),
                        ),
                )
            })
            .child(self.graph.clone())
            .into_any_element()
    }

    fn render_root(
        &self,
        root_idx: usize,
        root: &RootRepositoryStatus,
        look: &RootLook<'_>,
        window: &mut Window,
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
                    words(12.0, p.text_secondary, name.to_owned())
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .when(is_repository, |heading| {
                    heading.child(render_more_button(self, root, p, window, cx))
                })
        }));
        if !is_repository {
            let message = root.message.clone();
            return section.child(note(
                message.unwrap_or_else(|| "Folder is not a Git repository.".into()),
                p,
            ));
        }
        self.list.show_repository(&root.root_id);
        section = section.child(render_commit(
            self,
            root_idx,
            root,
            look.is_remote,
            p,
            window,
            cx,
        ));
        let is_cut = is_root_truncated(root);
        if is_cut && !root.changes.is_empty() {
            section = section.child(render_truncated_cap_strip(root.changes.len(), p));
        }

        let parts = partition_root_changes(&root.changes);
        let sequence = exclusive_sequence(root);
        let conflicts = sequence.map_or("Conflicts", ExclusiveSequence::conflict_group_title);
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
                sequence,
                view_mode: look.view_mode,
                filter_active,
                active_res: look.active_res,
                row_with_keyboard: self.list.row_with_keyboard(window, cx),
                trash_name: look.trash_name,
                is_remote: look.is_remote,
                palette: p,
            };
            section = section.child(render_group(&rows, title, &shown, count, cx));
        }
        if root.changes.is_empty() {
            let words = if is_cut {
                "This folder has changes too, but the list is full. Commit the changes of another folder first."
            } else {
                "No changes."
            };
            section.child(note(words, p))
        } else if nothing_shown {
            let which = if is_cut { "listed" } else { "changed" };
            section.child(note(
                format!("No {which} files match \"{}\".", look.filter),
                p,
            ))
        } else {
            section
        }
    }
}

impl EditorRail {
    pub(super) fn sync_git_rail(
        &mut self,
        project_id: Option<&str>,
        git_rail_visible: bool,
        repo_changed: bool,
        cx: &mut Context<Self>,
    ) {
        let entered = git_rail_visible && !self.git.was_visible;
        self.git.was_visible = git_rail_visible;
        if !git_rail_visible {
            return;
        }
        self.sync_git_rail_sections_for(project_id, cx);
        if entered || repo_changed {
            self.git.agent_marks.load(&self.state, cx);
            self.follow_merges(cx);
        }
    }

    pub(super) fn sync_git_rail_sections(&mut self, cx: &mut Context<Self>) {
        let pid = self
            .state
            .read(cx)
            .active_project
            .as_ref()
            .map(|p| p.id.clone());
        self.sync_git_rail_sections_for(pid.as_deref(), cx);
    }

    fn sync_git_rail_sections_for(&mut self, project_id: Option<&str>, cx: &mut Context<Self>) {
        let Some(pid) = project_id else {
            return;
        };
        let st = self.state.read(cx);
        if !st
            .repositories
            .roots
            .iter()
            .any(|r| r.state == "repository")
        {
            return;
        }
        let rs = st.runtime.repo_state();
        let (ref_stamp, stash_stamp) = (
            rs.ref_stamp(pid).unwrap_or(0),
            rs.stash_stamp(pid).unwrap_or(0),
        );
        let open = self.git.repositories_open;
        let stashes_needed = open
            || self
                .git
                .open_parts
                .iter()
                .any(|(_, p)| *p == RepositoryPart::Stashes);
        let worktrees_needed = open
            || self
                .git
                .open_parts
                .iter()
                .any(|(_, p)| *p == RepositoryPart::Worktrees);
        let stashes_key = (pid.to_owned(), stash_stamp);
        let stash_in_backoff = self
            .git
            .failed_stash
            .as_ref()
            .is_some_and(|(k, at)| *k == stashes_key && at.elapsed() < FAILED_RETRY_BACKOFF);
        let stash_loading =
            self.git.stash_read.is_some() && self.git.loading_stash.as_ref() == Some(&stashes_key);
        if stashes_needed
            && self.git.last_stashes_key.as_ref() != Some(&stashes_key)
            && !stash_in_backoff
            && !stash_loading
        {
            self.load_stashes_for_key(stashes_key, cx);
        }
        let worktrees_key = (pid.to_owned(), ref_stamp);
        if worktrees_needed && self.git.last_worktrees_key.as_ref() != Some(&worktrees_key) {
            self.load_worktrees_for_key(Some(worktrees_key), cx);
        }
    }

    fn load_stashes_for_key(&mut self, key: (String, u64), cx: &mut Context<Self>) {
        let expected = self
            .state
            .read(cx)
            .repositories
            .roots
            .iter()
            .filter(|r| r.state == "repository")
            .count();
        self.git.loading_stash = Some(key.clone());
        self.git.stash_read = self.read_repositories(
            |runtime, project_id, root_id| Some(runtime.git_stashes(project_id, root_id)),
            move |git, results| {
                if git.loading_stash.as_ref() == Some(&key) {
                    git.loading_stash = None;
                }
                let all_ok = results.len() == expected && results.values().all(Result::is_ok);
                git.stash_lists = results
                    .into_iter()
                    .filter_map(|(id, res)| Some((id, res.ok()?)))
                    .collect();
                if all_ok {
                    if git.failed_stash.as_ref().is_some_and(|(k, _)| *k == key) {
                        git.failed_stash = None;
                    }
                } else {
                    git.failed_stash = Some((key.clone(), Instant::now()));
                }
                git.last_stashes_key = all_ok.then_some(key);
            },
            cx,
        );
        if self.git.stash_read.is_none() {
            self.git.loading_stash = None;
        }
    }
}

pub(super) fn say_when_work_takes_long(cx: &mut Context<EditorRail>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(LONG_WORK).await;
        let _ = this.update(cx, |rail, cx| {
            rail.git.takes_long = true;
            cx.notify();
        });
    })
}

fn note(text: impl Into<SharedString>, p: SagePalette) -> Div {
    words(12.0, p.text_muted, text.into())
        .px(px(12.0))
        .py(px(4.0))
}

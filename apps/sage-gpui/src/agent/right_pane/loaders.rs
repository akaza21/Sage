//! Background async loaders for scoped diffs, pinned apps, and Git status.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Styled, div, px,
};
use gpui_component::{Icon, IconName, v_flex};
use sage_domain::repository::FileChange;
use sage_git::diff::GitDiffScope;
use sage_repo_state::RefreshReason;

use crate::editor::diff_model::PreparedDiff;
use crate::theme::SagePalette;

use super::header_model::ChangeScope;
use super::{AgentRightPane, CacheKey, MAX_DIFF_LINES};

pub(super) fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/')
        .map_or((path, ""), |(dir, file)| (file, dir))
}

pub(super) fn empty_state(icon: IconName, msg: &'static str, p: &SagePalette) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(20.0))
        .child(Icon::new(icon).size(px(20.0)).text_color(p.text_muted))
        .child(div().text_xs().text_color(p.text_muted).child(msg))
}

pub(super) fn notice_row(msg: &str, p: &SagePalette) -> AnyElement {
    div()
        .px(px(12.0))
        .py(px(14.0))
        .text_xs()
        .text_color(p.text_muted)
        .child(msg.to_owned())
        .into_any_element()
}

fn same_target_file(cached: &CacheKey, next: &CacheKey) -> bool {
    cached.0 == next.0 && cached.1 == next.1 && cached.2 == next.2 && cached.4 == next.4
}

fn scope_to_git(scope: ChangeScope) -> (Option<GitDiffScope>, u8) {
    match scope {
        ChangeScope::Staged => (Some(GitDiffScope::Staged), 1),
        ChangeScope::Unstaged => (Some(GitDiffScope::Unstaged), 2),
        ChangeScope::ThisTurn | ChangeScope::ThisChat => (None, 0),
    }
}

impl AgentRightPane {
    pub(super) fn clear_diff_cache(&mut self) {
        self.diff_cache = None;
        self.diff_surface.set_prepared(None);
        self.diff_requested_key = None;
        self.diff_loading = false;
        self.diff_task = None;
    }

    pub(super) fn sync_diff_prepared(&mut self, split: bool) {
        let diff = match &self.diff_cache {
            Some((_, Ok(d))) if !d.binary && !d.hunks.is_empty() => Some(d),
            _ => None,
        };
        let prepared = self.diff_surface.prepared.as_ref();
        match diff {
            Some(d) if prepared.is_none_or(|p| p.split != split) => {
                let prep = PreparedDiff::build(d, split, MAX_DIFF_LINES);
                self.diff_surface.set_prepared(Some(prep));
            }
            None if prepared.is_some() => self.diff_surface.set_prepared(None),
            _ => {}
        }
    }

    pub(super) fn sync_pinned_apps_async(&mut self, cx: &mut Context<Self>) {
        let (pid, expected_rev, runtime) = {
            let s = self.state.read(cx);
            (
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.pinned_apps_rev,
                s.runtime.clone(),
            )
        };
        let req = (pid.clone(), expected_rev);
        if self.pinned_apps_requested.as_ref() == Some(&req) {
            return;
        }
        self.pinned_apps_requested = Some(req.clone());
        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { runtime.pinned_apps(pid.as_deref()) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.pinned_apps_requested.as_ref() == Some(&req) {
                    pane.pinned_apps_task = None;
                    match outcome {
                        Ok((_, apps)) => {
                            pane.pinned_apps_cache = apps;
                            cx.notify();
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "Failed to load pinned web apps");
                        }
                    }
                }
            });
        }));
    }

    pub(super) fn sync_active_diff(&mut self, changes: &[FileChange], cx: &mut Context<Self>) {
        if changes.is_empty() {
            self.selected_change_idx = 0;
            self.last_change_count = 0;
            self.clear_diff_cache();
            return;
        }

        let (follow_latest, pid, revision, runtime) = {
            let s = self.state.read(cx);
            (
                s.right_pane_follow_latest,
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.git_revision,
                s.runtime.clone(),
            )
        };
        let shown = self.diff_cache.as_ref().map(|(key, _)| (&key.1, &key.2));
        let commented = shown.filter(|_| self.diff_surface.comment.is_some());
        let commented = commented.and_then(|file| {
            let mut files = changes.iter().map(|change| &change.resource);
            files.position(|shown| (&shown.root_id, &shown.relative_path) == file)
        });
        if let Some(index) = commented {
            self.selected_change_idx = index;
        } else if follow_latest && changes.len() > self.last_change_count {
            self.selected_change_idx = changes.len() - 1;
        }
        self.last_change_count = changes.len();
        self.selected_change_idx = self.selected_change_idx.min(changes.len() - 1);

        let Some(pid) = pid else {
            self.clear_diff_cache();
            return;
        };
        let resource = changes[self.selected_change_idx].resource.clone();
        let (git_scope, scope_tag) = scope_to_git(self.scope);
        let key: CacheKey = (
            pid.clone(),
            resource.root_id.clone(),
            resource.relative_path.clone(),
            revision,
            scope_tag,
        );
        if self.diff_cache.as_ref().is_some_and(|(k, _)| k == &key)
            || self.diff_requested_key.as_ref() == Some(&key)
        {
            return;
        }
        if !self
            .diff_cache
            .as_ref()
            .is_some_and(|(k, _)| same_target_file(k, &key))
        {
            self.diff_cache = None;
            self.diff_surface.clear_comment();
            self.diff_surface.set_prepared(None);
        }

        self.diff_requested_key = Some(key.clone());
        self.diff_loading = true;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .git_scoped_file_diff(&pid, &resource, git_scope)
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.diff_requested_key.as_ref() == Some(&key) {
                    let old = pane.diff_cache.take().and_then(|(_, diff)| diff.ok());
                    pane.diff_surface.follow_comment(old, result.as_ref().ok());
                    pane.diff_cache = Some((key, result));
                    pane.diff_surface.prepared = None;
                    pane.diff_loading = false;
                    pane.diff_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        self.diff_requested_key = None;
        if let Some((shown, _)) = &mut self.diff_cache {
            shown.3 = u64::MAX;
        }
        self.open_popover = None;
        let s = self.state.read(cx);
        if let Some(pid) = s.active_project.as_ref().map(|p| p.id.clone()) {
            s.refresh_repo_state(&pid, RefreshReason::UserRefresh);
        }
        cx.notify();
    }

    pub(super) fn effective_split(&self, expanded: bool) -> bool {
        self.split_diff_override.unwrap_or(expanded)
    }

    pub(super) fn is_diff_loading(&self) -> bool {
        self.diff_loading || self.diff_task.is_some()
    }

    pub(super) fn open_browser_url(
        &mut self,
        url: String,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .update(cx, |s, cx| s.open_or_focus_browser_url(url, cx))
            .is_some()
        {
            self.sync_browser_tabs_lifecycle(window, cx);
        }
        cx.notify();
    }

    pub(super) fn open_pinned_app(
        &mut self,
        app_id: String,
        url: String,
        scope: sage_workbench_store::PinnedAppScope,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .update(cx, |s, cx| {
                s.open_or_focus_pinned_app(app_id, url, scope, cx)
            })
            .is_some()
        {
            self.sync_browser_tabs_lifecycle(window, cx);
        }
        cx.notify();
    }
}

pub(super) fn render_no_project_files_empty(
    state: gpui::Entity<crate::state::WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    use gpui_component::Sizable as _;
    use gpui_component::button::{Button, ButtonVariants as _};
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .px(px(16.0))
        .py(px(24.0))
        .child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child("Open a project folder to browse files."),
        )
        .child(
            Button::new("rp-files-open-folder")
                .debug_selector(|| "rp-files-open-folder".into())
                .ghost()
                .xsmall()
                .icon(IconName::FolderOpen)
                .label("Open project folder…")
                .on_click(move |_, _, cx| {
                    crate::state::prompt_open_project_folder(state.clone(), cx);
                }),
        )
        .into_any_element()
}

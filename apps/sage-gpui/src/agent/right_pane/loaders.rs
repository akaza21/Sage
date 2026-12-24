//! Background async loaders for scoped diffs, pinned apps, and Git status.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Styled, Window, div,
    px,
};
use gpui_component::{Icon, IconName, v_flex};
use sage_core::error::AppResult;
use sage_domain::editor::{DiffHunk, FileDiff};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_repo_state::RefreshReason;
use similar::TextDiff;

use crate::editor::diff_model::{PreparedDiff, diff_line};
use crate::runtime::BackendRuntime;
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

pub(super) type ChatTurn = (String, Option<String>);

fn chat_diff(
    runtime: &BackendRuntime,
    project_id: &str,
    resource: &ResourceRef,
    chat: &ChatTurn,
) -> AppResult<FileDiff> {
    let uncommitted = runtime.git_file_diff(project_id, resource);
    let has_uncommitted = matches!(&uncommitted, Ok(diff) if diff.binary || !diff.hunks.is_empty());
    let edits = runtime.chat_edits_git_lacks(project_id, resource, chat, has_uncommitted)?;
    if edits.is_empty() {
        return uncommitted;
    }
    let hunks = edits.iter();
    Ok(FileDiff {
        resource: resource.clone(),
        hunks: hunks
            .flat_map(|edit| hunks_between(&edit.old_text, &edit.new_text))
            .collect(),
        binary: false,
        truncated: false,
    })
}

fn hunks_between(old: &str, new: &str) -> Vec<DiffHunk> {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .iter_hunks()
        .map(|hunk| DiffHunk {
            header: hunk.header().to_string(),
            lines: hunk.iter_changes().map(diff_line).collect(),
        })
        .collect()
}

impl AgentRightPane {
    pub(super) fn clear_diff_cache(&mut self) {
        let shown = self.diff_cache.take().and_then(|(_, diff)| diff.ok());
        self.diff_surface.follow_comment(shown, None);
        self.diff_surface.set_prepared(None);
        self.diff_requested_key = None;
        self.diff_loading = false;
        self.diff_task = None;
    }

    pub(super) fn sync_diff_prepared(&mut self, expanded: bool) {
        let split = self.effective_split(expanded);
        let is_open = expanded || !self.open_file.folded;
        let diff = match &self.diff_cache {
            Some((_, Ok(d))) if is_open && !d.binary && !d.hunks.is_empty() => Some(d),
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

    pub(super) fn sync_active_diff(
        &mut self,
        changes: &[FileChange],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_commented_file(changes, cx);
        if changes.is_empty() {
            self.selected_change_idx = 0;
            self.last_change_count = 0;
            self.swap_unsent_comment(changes, window, cx);
            self.clear_diff_cache();
            return;
        }

        let (follow_latest, pid, revision, runtime, chat) = {
            let s = self.state.read(cx);
            (
                s.right_pane_follow_latest,
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.git_revision,
                s.runtime.clone(),
                match self.scope {
                    ChangeScope::ThisTurn => {
                        s.active_chat_id.clone().zip(Some(s.right_pane_turn_id()))
                    }
                    ChangeScope::ThisChat => s.active_chat_id.clone().zip(Some(None)),
                    ChangeScope::Staged | ChangeScope::Unstaged => None,
                },
            )
        };
        if follow_latest && changes.len() > self.last_change_count {
            self.selected_change_idx = changes.len() - 1;
            self.reveal_change(None);
        }
        self.last_change_count = changes.len();
        self.selected_change_idx = self.selected_change_idx.min(changes.len() - 1);
        self.swap_unsent_comment(changes, window, cx);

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
            chat.clone(),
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
            self.diff_surface.set_prepared(None);
        }

        self.diff_requested_key = Some(key.clone());
        self.diff_loading = true;
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match &chat {
                        Some(chat) => chat_diff(&runtime, &pid, &resource, chat),
                        None => runtime.git_scoped_file_diff(&pid, &resource, git_scope),
                    }
                    .map_err(|err| err.public_message())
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
        window: &mut Window,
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
        window: &mut Window,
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

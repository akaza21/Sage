//! Background async loaders for scoped diffs, pinned apps, and Git status.

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Styled, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::repository::FileChange;
use sage_git::diff::GitDiffScope;
use sage_repo_state::RefreshReason;

use sage_gpui_core::diff::diff_model::PreparedDiff;
pub(super) use sage_gpui_core::runtime::ChatTurn;
use sage_gpui_core::state::{WorkbenchState, prompt_open_project_folder};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::tinted_icon;

use super::header_model::ChangeScope;
use super::{AgentRightPane, CacheKey, MAX_DIFF_LINES};

pub(super) fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/')
        .map_or((path, ""), |(dir, file)| (file, dir))
}

pub(super) fn search_pill(input: Input, icon_size: f32, p: &SagePalette) -> Div {
    let input = input.appearance(false).bordered(false).p_0();
    h_flex()
        .rounded(px(999.0))
        .bg(p.composer)
        .border_1()
        .child(tinted_icon(IconName::Search, icon_size, p.text_muted).flex_shrink_0())
        .child(div().flex_1().min_w_0().child(input))
}

pub(super) fn empty_state(icon: impl Into<Icon>, msg: &'static str, p: &SagePalette) -> Div {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(20.0))
        .child(tinted_icon(icon, 20.0, p.text_muted))
        .child(
            div()
                .text_size(ui_px(12.0))
                .text_color(p.text_muted)
                .child(msg),
        )
}

pub(super) fn notice_row(msg: &str, p: &SagePalette) -> AnyElement {
    div()
        .px(px(12.0))
        .py(px(14.0))
        .text_size(ui_px(12.0))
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
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let project = state.active_project.as_ref();
        let pid = project.map(|project| project.id.clone());
        let req = (pid.clone(), state.pinned_apps_rev);
        if self.pinned_apps_requested.as_ref() == Some(&req) {
            return;
        }
        self.pinned_apps_requested = Some(req.clone());
        self.pinned_apps_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx.background_spawn(async move { runtime.pinned_apps(pid.as_deref()) });
            let outcome = outcome.await;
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
                    ChangeScope::ThisTurn => s
                        .active_chat_id
                        .clone()
                        .zip(Some(s.right_pane_this_turn().0)),
                    ChangeScope::ThisChat => s.active_chat_id.clone().zip(Some(None)),
                    ChangeScope::Staged | ChangeScope::Unstaged => None,
                },
            )
        };
        let follows = follow_latest && self.scope != ChangeScope::ThisChat;
        if follows && changes.len() > self.last_change_count {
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
            let result = cx.background_spawn(async move {
                match &chat {
                    Some(chat) => {
                        let git = runtime.git_file_diff(&pid, &resource);
                        runtime.chat_diff(&pid, chat, &resource, git).0
                    }
                    None => runtime.git_scoped_file_diff(&pid, &resource, git_scope),
                }
                .map_err(|err| err.public_message())
            });
            let result = result.await;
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
        let state = &self.state;
        let tab = state.update(cx, |state, cx| state.open_or_focus_browser_url(url, cx));
        self.show_opened_tab(tab, window, cx);
    }

    pub(super) fn open_pinned_app(
        &mut self,
        app_id: String,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &self.state;
        let tab = state.update(cx, |state, cx| {
            state.open_or_focus_pinned_app(app_id, url, cx)
        });
        self.show_opened_tab(tab, window, cx);
    }

    fn show_opened_tab(&mut self, tab: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if tab.is_some() {
            self.show_opened_site(window, cx);
        }
        cx.notify();
    }
}

pub(super) fn render_no_project_files_empty(
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .px(px(16.0))
        .py(px(24.0))
        .child(
            div()
                .text_size(ui_px(12.0))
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
                    prompt_open_project_folder(state.clone(), cx);
                }),
        )
        .into_any_element()
}

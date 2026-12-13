//! Agent Mode right pane (`Files & preview`): `R01–R07`, `R12`.

mod artifact_diff;
mod artifact_editor;
mod artifact_menus;
pub mod artifact_model;
mod artifact_render;
mod artifact_toolbar;
mod artifacts;
mod changes;
mod diff_actions;
mod diff_view;
mod file_list;
mod file_peek;
mod loaders;
mod new_tab;
mod new_tab_lists;
mod popovers;
mod tab_strip;

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Context, Entity, ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment,
    ListState, MouseButton, ParentElement, Render, RenderImage, SharedString, Styled, Subscription,
    Task, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_flex;
use sage_domain::editor::FileDiff;
use sage_workbench_store::PinnedAppRecord;

use crate::browser::BrowserPane;
use crate::editor::diff_model::PreparedDiff;
use crate::state::{RightPaneLens, WorkbenchState};

pub(crate) use self::artifacts::collect_artifacts as collect_chat_artifacts;
use self::changes::ChangeScope;
use self::loaders::{drop_cached_file_image, empty_state, icon_btn, notice_row, split_path};
use self::popovers::RightPopover;

pub(super) const MAX_DIFF_LINES: usize = 800;
const BROWSER_IDLE_SLEEP_SECS: u64 = 60;

/// Cache key incorporating `(project_id, root_id, relative_path, revision, scope_tag)`.
pub(super) type CacheKey = (String, String, String, u64, u8);

pub(super) struct LoadedImagePeek {
    pub(super) image: Arc<RenderImage>,
    pub(super) format: ImageFormat,
    pub(super) byte_len: usize,
    pub(super) dimensions: Option<(u32, u32)>,
}

pub(super) enum FilePeekContent {
    Text {
        lines: Arc<Vec<SharedString>>,
        max_chars: usize,
    },
    Image(LoadedImagePeek),
}

pub(super) struct AgentRightPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) browser: Option<Entity<BrowserPane>>,
    browser_idle_task: Option<Task<()>>,
    scope: ChangeScope,
    open_popover: Option<RightPopover>,
    pub(super) split_diff_override: Option<bool>,
    pub(super) show_file_list: bool,
    pub(super) selected_change_idx: usize,
    pub(super) last_change_count: usize,
    pub(super) diff_cache: Option<(CacheKey, Result<FileDiff, String>)>,
    pub(super) diff_prepared: Option<(bool, PreparedDiff)>,
    pub(super) diff_list_state: ListState,
    pub(super) diff_requested_key: Option<CacheKey>,
    pub(super) diff_loading: bool,
    pub(super) diff_task: Option<Task<()>>,
    pub(super) file_cache: Option<(CacheKey, Result<FilePeekContent, String>)>,
    pub(super) file_requested_key: Option<CacheKey>,
    pub(super) file_loading: bool,
    pub(super) file_task: Option<Task<()>>,
    pub(super) git_task: Option<Task<()>>,
    pub(super) pinned_apps_cache: Vec<PinnedAppRecord>,
    pub(super) pinned_apps_project: Option<Option<String>>,
    pub(super) pinned_apps_task: Option<Task<()>>,
    pub(super) comment_line: Option<(usize, u32)>,
    pub(super) comment_input: Entity<InputState>,
    pub(super) ask_input: Entity<InputState>,
    pub(super) new_tab_url_input: Entity<InputState>,
    pub(super) selected_artifact_id: Option<String>,
    artifact_editor: artifact_editor::ArtifactEditorState,
    _subscriptions: Vec<Subscription>,
}

impl AgentRightPane {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let comment_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add a comment for the agent..."));
        let ask_input = cx.new(|cx| InputState::new(window, cx).placeholder("Ask anything"));
        let new_tab_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Enter a URL to preview"));
        let artifact_editor = artifact_diff::new_artifact_editor(window, cx);

        let subscriptions = vec![
            cx.observe_in(&state, window, |this, state, window, cx| {
                let (pending, preview_visible, preview_tab_open) = state.update(cx, |s, _| {
                    let pending = s.pending_preview_url.take();
                    let tab_open = s.right_pane_tabs.contains(&RightPaneLens::Preview)
                        || s.right_pane_lens == RightPaneLens::Preview;
                    let visible = pending.is_some()
                        || (s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                            && s.right_pane_open
                            && s.right_pane_lens == RightPaneLens::Preview);
                    (pending, visible, tab_open)
                });
                if let Some(url) = pending {
                    this.cancel_browser_idle_sleep();
                    this.open_preview_url(url, window, cx);
                } else if preview_visible {
                    this.cancel_browser_idle_sleep();
                    if let Some(browser) = &this.browser {
                        browser.update(cx, |b, cx| b.set_visible(true, cx));
                    }
                } else if !preview_tab_open {
                    this.browser_idle_task = None;
                    this.browser = None;
                } else if let Some(browser) = &this.browser {
                    browser.update(cx, |b, cx| b.set_visible(false, cx));
                    this.schedule_browser_idle_sleep(cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &comment_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit_inline_comment(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &ask_input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit_floating_ask(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &new_tab_url_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit_new_tab_url(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &artifact_editor.editor_input,
                window,
                |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change)
                        && !this.artifact_editor.suppress_editor_sync
                    {
                        this.pin_active_artifact(cx);
                        let next = input.read(cx).value().to_string();
                        this.artifact_editor.update_active_edited(next);
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &artifact_editor.comment_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit_artifact_comment(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &artifact_editor.save_path_input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => {
                        if this.artifact_editor.pending_overwrite_path.take().is_some() {
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        this.save_artifact_to_workspace_with_overwrite(false, cx);
                    }
                    _ => {}
                },
            ),
        ];

        cx.on_release(|this, cx| drop_cached_file_image(this.file_cache.take(), cx))
            .detach();

        Self {
            state,
            browser: None,
            browser_idle_task: None,
            scope: ChangeScope::ThisChat,
            open_popover: None,
            split_diff_override: None,
            show_file_list: true,
            selected_change_idx: 0,
            last_change_count: 0,
            diff_cache: None,
            diff_prepared: None,
            diff_list_state: ListState::new(0, ListAlignment::Top, px(240.0)),
            diff_requested_key: None,
            diff_loading: false,
            diff_task: None,
            file_cache: None,
            file_requested_key: None,
            file_loading: false,
            file_task: None,
            git_task: None,
            pinned_apps_cache: Vec::new(),
            pinned_apps_project: None,
            pinned_apps_task: None,
            comment_line: None,
            comment_input,
            ask_input,
            new_tab_url_input,
            selected_artifact_id: None,
            artifact_editor,
            _subscriptions: subscriptions,
        }
    }

    fn cancel_browser_idle_sleep(&mut self) {
        self.browser_idle_task = None;
    }

    fn schedule_browser_idle_sleep(&mut self, cx: &mut Context<Self>) {
        if self.browser_idle_task.is_some() || self.browser.is_none() {
            return;
        }
        self.browser_idle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(BROWSER_IDLE_SLEEP_SECS))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_idle_task = None;
                let s = pane.state.read(cx);
                let visible = s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                    && s.right_pane_open
                    && s.right_pane_lens == RightPaneLens::Preview;
                if !visible {
                    pane.browser = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn effective_split(&self, expanded: bool) -> bool {
        self.split_diff_override.unwrap_or(expanded)
    }

    pub(super) fn is_diff_loading(&self) -> bool {
        self.diff_loading || self.diff_task.is_some()
    }

    pub(super) fn is_file_loading(&self) -> bool {
        self.file_loading || self.file_task.is_some()
    }

    pub(super) fn is_git_refreshing(&self) -> bool {
        self.git_task.is_some()
    }

    pub(super) fn artifact_toast(
        &self,
        msg: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        let msg = msg.into();
        self.state.update(cx, |s, cx| {
            s.push_toast(msg, is_error);
            cx.notify();
        });
    }

    pub(super) fn ensure_browser(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPane> {
        self.cancel_browser_idle_sleep();
        if let Some(browser) = &self.browser {
            browser.update(cx, |b, cx| b.set_visible(true, cx));
            return browser.clone();
        }
        let state = self.state.clone();
        let browser = cx.new(|cx| BrowserPane::new(state, window, cx));
        self.browser = Some(browser.clone());
        browser
    }
}

impl Render for AgentRightPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(url) = self.state.update(cx, |s, _| s.pending_preview_url.take()) {
            self.open_preview_url(url, window, cx);
        }
        let (lens, expanded, palette) = {
            let s = self.state.read(cx);
            (s.right_pane_lens, s.right_pane_expanded, s.palette())
        };
        if lens == RightPaneLens::Preview {
            let _ = self.ensure_browser(window, cx);
        }
        let changes = if lens == RightPaneLens::Changes {
            let list = changes::collect_changes(self.state.read(cx), self.scope);
            self.sync_active_diff(&list, cx);
            let split = self.effective_split(expanded);
            self.sync_diff_prepared(split);
            list
        } else {
            Vec::new()
        };
        if lens == RightPaneLens::File {
            self.sync_active_file(cx);
        }
        if lens == RightPaneLens::NewTab {
            self.sync_pinned_apps_async(cx);
        }
        if lens == RightPaneLens::Artifacts {
            let active = self.resolve_active_artifact(cx).map(|(cid, art)| {
                let suggested = artifacts::suggest_artifact_path(&art);
                (cid, art.id, art.markdown, suggested)
            });
            self.sync_artifact_editor(active, window, cx);
        }

        let s = self.state.read(cx);
        let tab_strip = tab_strip::render_tab_strip(self, s, &palette, cx);
        let popover = (lens == RightPaneLens::Changes)
            .then_some(self.open_popover)
            .flatten()
            .map(|kind| popovers::render_popover(self, kind, s, changes.len(), &palette, cx));
        let floating_ask =
            expanded.then(|| diff_actions::render_floating_ask_pill(self, &palette, cx));
        let body = match lens {
            RightPaneLens::Changes => {
                changes::render_changes_view(self, &changes, expanded, &palette, cx)
            }
            RightPaneLens::File => {
                file_peek::render_file_peek(self, s.right_pane_file.as_ref(), &palette, cx)
            }
            RightPaneLens::NewTab => new_tab::render_new_tab(self, s, &palette, cx),
            RightPaneLens::Preview => self
                .browser
                .clone()
                .map(|b| {
                    div()
                        .flex_1()
                        .min_h_0()
                        .size_full()
                        .child(b)
                        .into_any_element()
                })
                .unwrap_or_else(|| div().into_any_element()),
            RightPaneLens::Artifacts => artifact_render::render_artifacts(
                self,
                s.active_chat_id
                    .as_deref()
                    .and_then(|id| s.chat_pages.get(id)),
                &palette,
                cx,
            ),
        };

        let dismiss_ent = cx.entity();
        v_flex()
            .size_full()
            .relative()
            .bg(palette.card)
            .text_color(palette.text_primary)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.open_popover.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(tab_strip)
            .child(body)
            .when_some(popover, |d, pop| {
                d.child(
                    div()
                        .id("rp-popover-scrim")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            dismiss_ent.update(cx, |t, cx| {
                                t.open_popover = None;
                                cx.notify();
                            });
                        })
                        .child(pop),
                )
            })
            .when_some(floating_ask, |d, pill| d.child(pill))
    }
}

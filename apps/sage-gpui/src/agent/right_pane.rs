//! Agent Mode right pane (`Files & preview`): `R01–R07`, `R12`.

mod artifact_annotations;
mod artifact_body;
mod artifact_db_ops;
mod artifact_diff;
mod artifact_editor;
mod artifact_menus;
pub mod artifact_model;
mod artifact_render;
mod artifact_store;
mod artifact_toolbar;
mod artifacts;
mod changes;
mod diff_actions;
mod diff_view;
mod file_list;
mod file_peek;
mod file_peek_body;
mod file_peek_menus;
mod file_tree;
mod file_tree_view;
mod header_model;
mod loaders;
mod new_tab;
mod new_tab_lists;
mod popovers;
mod tab_strip;

use std::sync::Arc;

use gpui::{
    Context, Entity, ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment,
    ListState, MouseButton, ParentElement, Render, RenderImage, Styled, Subscription, Task, Window,
    div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_flex;
use sage_domain::editor::FileDiff;
use sage_workbench_store::PinnedAppRecord;

use crate::browser::BrowserPane;
use crate::editor::diff_model::PreparedDiff;
use crate::mermaid::highlight::HighlightedLine;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::terminal::TerminalDock;

pub(crate) use self::artifacts::collect_artifacts as collect_chat_artifacts;
use self::changes::ChangeScope;
pub use self::file_peek_menus::is_safe_external_open_path;
use self::loaders::{drop_cached_file_image, empty_state, icon_btn, notice_row, split_path};
use self::popovers::RightPopover;

pub(super) const MAX_DIFF_LINES: usize = 800;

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
        raw: Arc<String>,
        lines: Arc<Vec<HighlightedLine>>,
        max_chars: usize,
    },
    Image {
        peek: LoadedImagePeek,
        svg_lines: Option<Arc<Vec<HighlightedLine>>>,
        svg_max_chars: usize,
    },
    Unpreviewable {
        reason: String,
        byte_len: u64,
    },
}

pub(super) struct AgentRightPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) terminal_dock: Entity<TerminalDock>,
    pub(super) browser: Option<Entity<BrowserPane>>,
    pub(super) browser_idle_task: Option<Task<()>>,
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
    pub(super) file_view_source: bool,
    pub(super) file_word_wrap: bool,
    pub(super) file_open_menu: bool,
    pub(super) file_peek_scroll: gpui::UniformListScrollHandle,
    pub(super) file_scrolled_line: Option<(String, usize)>,
    file_tree: file_tree::RightPaneFileTree,
    pub(super) git_task: Option<Task<()>>,
    pub(super) pinned_apps_cache: Vec<PinnedAppRecord>,
    pub(super) pinned_apps_project: Option<Option<String>>,
    pub(super) pinned_apps_task: Option<Task<()>>,
    pub(super) comment_line: Option<(usize, u32)>,
    pub(super) comment_input: Entity<InputState>,
    pub(super) ask_input: Entity<InputState>,
    pub(super) new_tab_url_input: Entity<InputState>,
    pub(super) new_tab_search_idx: usize,
    pub(super) selected_artifact_id: Option<String>,
    focus_tracker: header_model::RightPaneFocusTracker,
    db_artifacts: artifact_store::DbArtifactsCache,
    artifact_annotations: artifact_annotations::ArtifactAnnotationsState,
    artifact_editor: artifact_editor::ArtifactEditorState,
    _subscriptions: Vec<Subscription>,
}

impl AgentRightPane {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let comment_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add a comment for the agent..."));
        let ask_input = cx.new(|cx| InputState::new(window, cx).placeholder("Ask anything"));
        let new_tab_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search files or enter a URL"));
        let file_tree = file_tree::RightPaneFileTree::new(window, cx);
        let artifact_editor = artifact_diff::new_artifact_editor(window, cx);
        let artifact_annotations = artifact_annotations::ArtifactAnnotationsState::new(window, cx);

        let subscriptions = vec![
            cx.observe_in(&state, window, |this, state, window, cx| {
                this.on_workbench_state_changed(&state, window, cx);
            }),
            cx.observe(&terminal_dock, |_, _, cx| cx.notify()),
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
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.on_new_tab_query_changed(cx),
                    InputEvent::PressEnter { .. } => this.submit_new_tab_url(window, cx),
                    _ => {}
                },
            ),
            file_tree::RightPaneFileTree::subscribe_filter(&file_tree.filter_input, window, cx),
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
            Self::subscribe_annotation_edit_input(&artifact_annotations.edit_input, window, cx),
        ];

        cx.on_release(|this, cx| drop_cached_file_image(this.file_cache.take(), cx))
            .detach();

        let focus_tracker = {
            let s = state.read(cx);
            header_model::RightPaneFocusTracker::new(
                s.right_pane_open,
                s.right_pane_lens,
                s.artifacts_revision,
                s.active_chat_id.clone(),
            )
        };
        Self {
            state,
            terminal_dock,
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
            file_view_source: false,
            file_word_wrap: false,
            file_open_menu: false,
            file_peek_scroll: gpui::UniformListScrollHandle::new(),
            file_scrolled_line: None,
            file_tree,
            git_task: None,
            pinned_apps_cache: Vec::new(),
            pinned_apps_project: None,
            pinned_apps_task: None,
            comment_line: None,
            comment_input,
            ask_input,
            new_tab_url_input,
            new_tab_search_idx: 0,
            selected_artifact_id: None,
            focus_tracker,
            db_artifacts: artifact_store::DbArtifactsCache::default(),
            artifact_annotations,
            artifact_editor,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn effective_split(&self, expanded: bool) -> bool {
        self.split_diff_override.unwrap_or(expanded)
    }

    pub(super) fn is_diff_loading(&self) -> bool {
        self.diff_loading || self.diff_task.is_some()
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
}

impl Render for AgentRightPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(url) = self.state.update(cx, |s, _| s.pending_preview_url.take()) {
            self.open_preview_url(url, window, cx);
        }
        if let Some((rid, rel)) = self
            .state
            .update(cx, |s, _| s.pending_right_pane_folder.take())
        {
            let st = self.state.clone();
            self.file_tree.sync_and_reveal(rid, rel, &st, window, cx);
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
            let st = self.state.clone();
            self.file_tree.sync_for_active_project(&st, cx);
            self.sync_active_file(cx);
            file_peek::sync_target_line_scroll(self, cx);
        }
        if lens == RightPaneLens::NewTab {
            self.sync_pinned_apps_async(cx);
            self.sync_db_artifacts_async(cx);
        }
        if lens == RightPaneLens::Artifacts {
            self.sync_artifacts_lens(window, cx);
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
            RightPaneLens::Preview => self.browser.clone().map_or_else(
                || div().into_any_element(),
                |b| {
                    div()
                        .flex_1()
                        .min_h_0()
                        .size_full()
                        .child(b)
                        .into_any_element()
                },
            ),
            RightPaneLens::Artifacts => artifact_render::render_artifacts(self, &palette, cx),
            RightPaneLens::Terminal => div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(self.terminal_dock.clone())
                .into_any_element(),
        };

        let dismiss_ent = cx.entity();
        let body_wrap = if matches!(lens, RightPaneLens::Preview | RightPaneLens::Terminal) {
            v_flex().flex_1().min_h_0().w_full().child(body)
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .pr(px(2.0))
                .pb(px(6.0))
                .child(body)
        };
        v_flex()
            .size_full()
            .relative()
            .text_color(palette.text_primary)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && (this.open_popover.take().is_some()
                        || std::mem::take(&mut this.file_open_menu))
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(tab_strip)
            .child(body_wrap)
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

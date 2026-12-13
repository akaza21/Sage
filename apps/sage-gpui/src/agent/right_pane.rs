//! Agent Mode right pane (`Files & preview`): `R01–R07`, `R12`.

mod artifact_diff;
mod artifact_editor;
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

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, Hsla, ImageFormat, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, RenderImage, Stateful, Styled,
    Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Icon, IconName, v_flex};
use sage_domain::editor::FileDiff;

use crate::browser::BrowserPane;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

pub(crate) use self::artifacts::collect_artifacts as collect_chat_artifacts;
use self::changes::ChangeScope;
use self::popovers::RightPopover;

pub(super) const MAX_DIFF_LINES: usize = 800;

/// Cache key incorporating `git_revision` / save revision so streaming tokens don't spam `git diff`.
pub(super) type CacheKey = (String, String, String, u64);

pub(super) struct LoadedImagePeek {
    pub(super) image: Arc<RenderImage>,
    pub(super) format: ImageFormat,
    pub(super) byte_len: usize,
    pub(super) dimensions: Option<(u32, u32)>,
}

fn drop_cached_file_image(
    cache: Option<(CacheKey, Result<FilePeekContent, String>)>,
    cx: &mut App,
) {
    if let Some((_, Ok(FilePeekContent::Image(old)))) = cache {
        crate::editor::image_tab::drop_render_image(old.image, cx);
    }
}

pub(super) enum FilePeekContent {
    Text(String),
    Image(LoadedImagePeek),
}

pub(super) struct AgentRightPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) browser: Option<Entity<BrowserPane>>,
    scope: ChangeScope,
    open_popover: Option<RightPopover>,
    pub(super) split_diff_override: Option<bool>,
    pub(super) show_file_list: bool,
    pub(super) selected_change_idx: usize,
    pub(super) last_change_count: usize,
    pub(super) diff_cache: Option<(CacheKey, Result<FileDiff, String>)>,
    pub(super) diff_requested_key: Option<CacheKey>,
    pub(super) diff_loading: bool,
    pub(super) diff_task: Option<Task<()>>,
    pub(super) file_cache: Option<(CacheKey, Result<FilePeekContent, String>)>,
    pub(super) file_requested_key: Option<CacheKey>,
    pub(super) file_loading: bool,
    pub(super) file_task: Option<Task<()>>,
    pub(super) git_task: Option<Task<()>>,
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
                let (pending, keep_browser) = state.update(cx, |s, _| {
                    let pending = s.pending_preview_url.take();
                    let keep = pending.is_some()
                        || (s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                            && s.right_pane_open
                            && s.right_pane_lens == RightPaneLens::Preview);
                    (pending, keep)
                });
                if let Some(url) = pending {
                    this.open_preview_url(url, window, cx);
                } else if !keep_browser && this.browser.is_some() {
                    // Unmount & reap headless Chromium even when the right pane is hidden.
                    this.browser = None;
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
            scope: ChangeScope::ThisChat,
            open_popover: None,
            split_diff_override: None,
            show_file_list: true,
            selected_change_idx: 0,
            last_change_count: 0,
            diff_cache: None,
            diff_requested_key: None,
            diff_loading: false,
            diff_task: None,
            file_cache: None,
            file_requested_key: None,
            file_loading: false,
            file_task: None,
            git_task: None,
            comment_line: None,
            comment_input,
            ask_input,
            new_tab_url_input,
            selected_artifact_id: None,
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

    pub(super) fn is_file_loading(&self) -> bool {
        self.file_loading || self.file_task.is_some()
    }

    pub(super) fn is_git_refreshing(&self) -> bool {
        self.git_task.is_some()
    }

    pub(super) fn clear_diff_cache(&mut self) {
        self.diff_cache = None;
        self.diff_requested_key = None;
        self.diff_loading = false;
        self.diff_task = None;
    }

    pub(super) fn set_file_cache(
        &mut self,
        next: Option<(CacheKey, Result<FilePeekContent, String>)>,
        cx: &mut Context<Self>,
    ) {
        drop_cached_file_image(std::mem::replace(&mut self.file_cache, next), cx);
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
        if let Some(browser) = &self.browser {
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
            list
        } else {
            Vec::new()
        };
        if lens == RightPaneLens::File {
            self.sync_active_file(cx);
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

pub(super) fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/')
        .map_or((path, ""), |(dir, file)| (file, dir))
}

pub(super) fn icon_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    sz: f32,
    fg: Hsla,
    hover_bg: Hsla,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |h| h.bg(hover_bg))
        .child(Icon::new(icon).size(px(sz)).text_color(fg))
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

//! Agent Mode right pane (`Files & preview`): `R01–R07`, `R12`.

mod artifact_annotation_targets;
mod artifact_annotations;
mod artifact_body;
mod artifact_comments;
mod artifact_db_ops;
mod artifact_diff;
mod artifact_editor;
mod artifact_explorer;
mod artifact_list;
mod artifact_media_live;
mod artifact_menus;
mod artifact_render;
mod artifact_store;
pub(super) mod artifact_sync;
mod artifact_toolbar;
pub(super) mod artifact_writing;
mod artifacts;
mod browser_tab_hover;
mod browser_tabs;
mod change_list;
mod changes;
mod comments_drawer;
mod diff_actions;
mod diff_view;
mod file_list;
mod file_tree;
mod file_tree_view;
mod html_spatial_comments;
use sage_gpui_core::agent_shared::header_model;
pub(crate) use sage_gpui_core::agent_shared::{artifact_catalog, artifact_drag, artifact_model};
mod keyboard;
mod loaders;
mod new_tab;
mod new_tab_lists;
mod popovers;
mod tab_pill;
mod tab_strip;
mod terminal_tabs;
mod unsent_comments;
pub(super) mod workspace_preview_cache;

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    Context, Entity, FocusHandle, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_flex;
use sage_domain::editor::FileDiff;
use sage_workbench_store::PinnedAppRecord;

use sage_gpui_core::browser::BrowserPane;
use sage_gpui_core::diff::comment_box::comment_enter_subscription;
use sage_gpui_core::diff::diff_surface::DiffSurface;
use sage_gpui_core::state::deleted_chats::ChatForgotten;
use sage_gpui_core::state::{RightPaneLens, WorkbenchState};
use sage_gpui_core::terminal::TerminalDock;

use self::header_model::ChangeScope;
use self::loaders::{empty_state, notice_row, split_path};
use self::popovers::RightPopover;
use super::chat_pane::ChatPane;

pub(super) const MAX_DIFF_LINES: usize = 800;

/// Cache key incorporating `(project_id, root_id, relative_path, revision, scope_tag)`.
pub(super) type CacheKey = (String, String, String, u64, u8, Option<loaders::ChatTurn>);

pub struct AgentRightPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) terminal_dock: Entity<TerminalDock>,
    focus: FocusHandle,
    active_tab_focus: FocusHandle,
    pub(super) tab_strip_scroll: gpui::ScrollHandle,
    pub(super) last_revealed_tab: Option<(RightPaneLens, usize, usize)>,
    pub(super) browsers: HashMap<u64, Entity<BrowserPane>>,
    browser_hover: browser_tab_hover::BrowserHoverState,
    pub(super) browser_lifecycle: sage_gpui_core::browser::BrowserTabLifecycle,
    pub(super) browser_lifecycle_task: Option<(std::time::Instant, Task<()>)>,
    pub(super) browser_mem_sample_task: Option<Task<()>>,
    pub(super) last_probed_new_tab: bool,
    pub(super) detected_dev_ports: Vec<u16>,
    pub(super) dev_probe_task: Option<Task<()>>,
    scope: ChangeScope,
    open_popover: Option<RightPopover>,
    pub(super) split_diff_override: Option<bool>,
    pub(super) show_file_list: bool,
    open_file: change_list::OpenFile,
    pub(super) selected_change_idx: usize,
    pub(super) last_change_count: usize,
    pub(super) diff_cache: Option<(CacheKey, Result<FileDiff, String>)>,
    pub(super) diff_surface: DiffSurface,
    unsent: unsent_comments::UnsentComments,
    pub(super) diff_requested_key: Option<CacheKey>,
    pub(super) diff_loading: bool,
    pub(super) diff_task: Option<Task<()>>,
    file_tree: file_tree::RightPaneFileTree,
    pub(super) file_context_menu: Option<sage_gpui_core::file_actions::FileContextMenuTarget>,
    pub(super) root_bounds: sage_gpui_core::popover::BoundsCell,
    pub(super) pinned_apps_cache: Vec<PinnedAppRecord>,
    pub(super) pinned_apps_requested: Option<(Option<String>, u64)>,
    pub(super) pinned_apps_task: Option<Task<()>>,
    rail_hover_prewarm: browser_tabs::RailHoverPrewarmState,
    pub(super) ask_input: Entity<InputState>,
    pub(super) new_tab_url_input: Entity<InputState>,
    new_tab_search: new_tab_lists::NewTabSearchState,
    pub(super) selected_artifact_id: Option<String>,
    focus_tracker: header_model::RightPaneFocusTracker,
    db_artifacts: artifact_store::DbArtifactsCache,
    workspace_previews: workspace_preview_cache::WorkspacePreviewCache,
    reading: artifact_writing::ArtifactReading,
    artifact_annotations: artifact_annotations::ArtifactAnnotationsState,
    artifact_editor: artifact_editor::ArtifactEditorState,
    artifact_explorer: artifact_explorer::ArtifactExplorerState,
    /// Live HTML sandbox (keyed by chat and artifact) while an HTML artifact is in
    /// Preview; `None` whenever it is not visible, so its server and browser hold no idle RAM.
    html_live: artifact_sync::HtmlLiveSlot,
    media_live: Option<artifact_media_live::MediaLiveSlot>,
    html_ui: artifact_media_live::HtmlTransientState,
    subagent_pane: Option<Entity<ChatPane>>,
    _subscriptions: Vec<Subscription>,
}

impl AgentRightPane {
    pub fn new(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let diff_surface = DiffSurface::new("Add a comment for the agent…", window, cx);
        let ask_input = cx.new(|cx| InputState::new(window, cx).placeholder("Ask anything"));
        let new_tab_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search files or enter a URL"));
        let file_tree = file_tree::RightPaneFileTree::new(window, cx);
        let artifact_editor = artifact_diff::new_artifact_editor(window, cx);
        let artifact_annotations = artifact_annotations::ArtifactAnnotationsState::new(window, cx);
        let artifact_explorer = artifact_explorer::ArtifactExplorerState::new(window, cx);

        let subscriptions = vec![
            cx.on_release(|this, cx| {
                this.browser_hover.drop_all_thumbnails(cx);
                this.rail_hover_prewarm.drop_predecoded(cx);
                if let Some((_, Ok(mut preview))) = this.html_live.take() {
                    preview.clear_placeholder_thumb(cx);
                }
                this.media_live = None;
                this.state.update(cx, |s, cx| s.html_thumb_cache.clear(cx));
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.dismiss_browser_tab_hover(cx);
                    this.dismiss_rail_hover_prewarm(cx);
                }
            }),
            cx.observe_in(&state, window, |this, s, w, cx| {
                this.on_workbench_state_changed(&s, w, cx);
            }),
            cx.subscribe(&state, |this, _, ChatForgotten(chat), _| {
                this.artifact_annotations.forget_chat(chat);
                this.artifact_editor.forget_chat(chat);
            }),
            cx.observe(&terminal_dock, |_, _, cx| cx.notify()),
            comment_enter_subscription(&diff_surface, window, cx),
            cx.subscribe_in(
                &ask_input,
                window,
                |this, _, ev: &InputEvent, w, cx| match ev {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit_floating_ask(w, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &new_tab_url_input,
                window,
                |this, _, ev: &InputEvent, w, cx| {
                    this.on_new_tab_input_event(ev, w, cx);
                },
            ),
            file_tree::RightPaneFileTree::subscribe_filter(&file_tree.filter_input, window, cx),
            cx.subscribe_in(
                &artifact_editor.editor_input,
                window,
                |this, input, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change)
                        && !this.artifact_editor.suppress_editor_sync
                    {
                        this.pin_active_artifact(cx);
                        this.artifact_editor
                            .update_active_edited(input.read(cx).value().to_string());
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &artifact_editor.comment_input,
                window,
                |this, _, ev: &InputEvent, w, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.submit_artifact_comment(w, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &artifact_editor.save_path_input,
                window,
                |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change
                        if this.artifact_editor.pending_overwrite_path.take().is_some() =>
                    {
                        cx.notify()
                    }
                    InputEvent::PressEnter { .. } => {
                        this.save_artifact_to_workspace_with_overwrite(false, cx)
                    }
                    _ => {}
                },
            ),
            Self::subscribe_annotation_edit_input(&artifact_annotations.edit_input, window, cx),
            cx.subscribe_in(
                &artifact_explorer.search_input,
                window,
                |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let explorer = &mut this.artifact_explorer;
                        explorer.show_group(explorer.group_filter);
                        cx.notify();
                    }
                },
            ),
        ];

        let (focus_tracker, start_on_new_tab) = {
            let s = state.read(cx);
            (
                header_model::RightPaneFocusTracker::new(s),
                s.right_pane_open && s.right_pane_lens == RightPaneLens::NewTab,
            )
        };
        let mut pane = Self {
            state,
            terminal_dock,
            focus: cx.focus_handle(),
            active_tab_focus: cx.focus_handle().tab_stop(true),
            tab_strip_scroll: gpui::ScrollHandle::new(),
            last_revealed_tab: None,
            browsers: HashMap::new(),
            browser_hover: Default::default(),
            browser_lifecycle: Default::default(),
            browser_lifecycle_task: None,
            browser_mem_sample_task: None,
            last_probed_new_tab: start_on_new_tab,
            detected_dev_ports: Vec::new(),
            dev_probe_task: None,
            scope: ChangeScope::ThisChat,
            open_popover: None,
            split_diff_override: None,
            show_file_list: true,
            open_file: Default::default(),
            selected_change_idx: 0,
            last_change_count: 0,
            diff_cache: None,
            diff_surface,
            unsent: Default::default(),
            diff_requested_key: None,
            diff_loading: false,
            diff_task: None,
            file_tree,
            file_context_menu: None,
            root_bounds: Default::default(),
            pinned_apps_cache: Vec::new(),
            pinned_apps_requested: None,
            pinned_apps_task: None,
            rail_hover_prewarm: Default::default(),
            ask_input,
            new_tab_url_input,
            new_tab_search: Default::default(),
            selected_artifact_id: None,
            focus_tracker,
            db_artifacts: Default::default(),
            workspace_previews: Default::default(),
            reading: Default::default(),
            artifact_annotations,
            artifact_editor,
            artifact_explorer,
            html_live: None,
            media_live: None,
            html_ui: Default::default(),
            subagent_pane: None,
            _subscriptions: subscriptions,
        };
        pane.sync_pinned_apps_async(cx);
        if start_on_new_tab {
            pane.probe_dev_servers_async(cx);
        }
        pane
    }
}

impl Render for AgentRightPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_browser_tabs_lifecycle(window, cx);
        self.sync_pinned_apps_async(cx);
        self.diff_surface.focus_pending_comment(window, cx);
        if let Some((rid, rel)) = self
            .state
            .update(cx, |s, _| s.pending_right_pane_folder.take())
        {
            self.file_tree
                .sync_and_reveal(rid, rel, &self.state, window, cx);
        }
        let s = self.state.read(cx);
        let (lens, expanded, palette) = (s.right_pane_lens, s.right_pane_expanded, s.palette());
        let buttons = match lens {
            RightPaneLens::Browser(id) => s.browser_tab_meta(id).map_or(0, |meta| {
                let is_pinned = tab_strip::pinned_app_of(self, meta).is_some();
                usize::from(is_pinned) + usize::from(meta.audible || meta.muted)
            }),
            _ => 0,
        };
        let shown = Some((lens, s.right_pane_tabs.len(), buttons));
        let reveals_active_tab = std::mem::replace(&mut self.last_revealed_tab, shown) != shown;
        let mut changes = Rc::default();
        match lens {
            RightPaneLens::Browser(id) if !self.browsers.contains_key(&id) => {
                let _ = self.mount_browser_tab(id, true, window, cx);
            }
            RightPaneLens::Changes => {
                changes = self.sync_changes(expanded, window, cx);
            }
            RightPaneLens::Files => self.file_tree.sync_for_active_project(&self.state, cx),
            RightPaneLens::NewTab => {
                self.sync_db_artifacts_async(cx);
            }
            RightPaneLens::Artifacts => self.sync_artifacts_lens(window, cx),
            _ => {}
        }
        self.dismiss_rail_hover_once_mounted(window, cx);
        if lens != RightPaneLens::Artifacts {
            self.drop_html_live_capturing_thumb(cx);
        }
        if self.state.read(cx).right_pane_subagents.tabs.is_empty() {
            self.subagent_pane = None;
        }

        let tab_strip = tab_strip::render_tab_strip(self, reveals_active_tab, &palette, cx);
        let popover = (lens == RightPaneLens::Changes)
            .then_some(self.open_popover)
            .flatten()
            .map(|kind| popovers::render_popover(self, kind, changes.len(), &palette, cx));
        let floating_ask =
            expanded.then(|| diff_actions::render_floating_ask_pill(self, &palette, cx));
        let body = match lens {
            RightPaneLens::Changes => {
                changes::render_changes_view(self, &changes, expanded, &palette, cx)
            }
            RightPaneLens::Files => self.file_tree.render(self, &palette, cx),
            RightPaneLens::NewTab => new_tab::render_new_tab(self, &palette, window, cx),
            RightPaneLens::Browser(id) => self
                .browsers
                .get(&id)
                .cloned()
                .map_or_else(|| div().into_any_element(), |b| b.into_any_element()),
            RightPaneLens::Artifacts => {
                artifact_render::render_artifacts(self, &palette, window, cx)
            }
            RightPaneLens::Terminal => self.terminal_dock.clone().into_any_element(),
            RightPaneLens::Subagent(_) => {
                let (st, slot) = (self.state.clone(), super::ChatSlot::RightSubagent);
                (self.subagent_pane)
                    .get_or_insert_with(|| cx.new(|cx| ChatPane::new(st, slot, window, cx)))
                    .clone()
                    .into_any_element()
            }
        };

        let pad_body = !matches!(lens, RightPaneLens::Browser(_) | RightPaneLens::Terminal);
        v_flex()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .text_color(palette.text_primary)
            .capture_any_mouse_down(
                cx.listener(|this, _, _, cx| this.dismiss_browser_tab_hover(cx)),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_browser_tab_hover(cx)))
            .child(sage_gpui_core::popover::bounds_tracker(
                self.root_bounds.clone(),
            ))
            .child(tab_strip)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(pad_body, |d| d.pr(px(2.0)).pb(px(6.0)))
                    .child(body),
            )
            .when_some(
                browser_tab_hover::render_browser_tab_hover_preview(self, window, &palette, cx),
                |d, card| d.child(card),
            )
            .when_some(popover, |d, pop| d.child(pop))
            .when_some(floating_ask, |d, pill| d.child(pill))
            .when_some(
                file_tree_view::render_files_tree_context_menu(self, window, cx),
                |d, menu| d.child(menu),
            )
    }
}

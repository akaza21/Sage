//! Editor Mode root view (`EditorView` / `EditorMode`).
//!
//! Pure Editor layout per `AGENTS.md` and `sage-ui-refresh`:
//! - `#161615` matte tray with `8px` gutters
//! - Left `48px` Activity Rail + collapsible `256px` sidebar (Explorer / Search / Git / Outline)
//! - Center `10px`-rounded `#1B1B1A` inset card with optional `EditorReviewBar`, single
//!   `File | Diff | Settings` tab strip, inline dirty-tab close confirmation, active tab
//!   surface, and toggleable `22px` status bar
//! - Bounded dismissible single-chat `ReviewPopover` (Docked card, Floating card, or Pill)

mod code_tab;
mod code_tab_bar;
mod code_tab_find;
mod code_tab_io;
mod diff_inline;
mod diff_render;
mod diff_tab;
pub mod image_tab;
mod rail;
mod rail_explorer;
mod rail_git;
mod rail_outline;
mod rail_rows;
mod rail_search;
mod review_bar;
mod review_parts;
mod review_popover;
mod status_bar;
mod tab_strip;

use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Context, DragMoveEvent, Entity, Subscription, Window, div, prelude::*};
use gpui_component::{h_flex, v_flex};
use sage_ui_model::EditorChatPopoverMode;

use crate::settings::SettingsView;
use crate::shell::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_vertical_splitter_with_click,
};
use crate::state::{EditorTab, EditorTabKind, WorkbenchState};
use crate::theme::SagePalette;

use self::code_tab::CodeTabView;
pub use self::code_tab::format_line_ending_label;
use self::diff_tab::DiffTabView;
use self::image_tab::{ImageTabView, image_format_for_path};
use self::rail::{EditorRail, EditorRailEvent};
pub use self::rail_explorer::{select_visible_refresh_dirs, select_visible_refresh_subtree};
use self::review_bar::render_review_bar;
use self::review_popover::ReviewPopover;
use self::status_bar::{ActiveTabMeta, render_empty_state, render_status_bar};
use self::tab_strip::{render_close_confirm_banner, render_tab_strip};

pub type EditorMode = EditorView;

pub struct EditorView {
    pub state: Entity<WorkbenchState>,
    rail: Entity<EditorRail>,
    review_popover: Entity<ReviewPopover>,
    code_tabs: HashMap<String, Entity<CodeTabView>>,
    image_tabs: HashMap<String, Entity<ImageTabView>>,
    diff_tabs: HashMap<String, Entity<DiffTabView>>,
    settings_view: Option<Entity<SettingsView>>,
    pub(super) confirm_close_tab: Option<String>,
    pub(super) hovered_tab: Option<String>,
    pending_jump_line: Option<usize>,
    dragging_rail: bool,
    _subs: Vec<Subscription>,
}

impl EditorView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rail = cx.new(|cx| EditorRail::new(state.clone(), window, cx));
        let review_popover = cx.new(|cx| ReviewPopover::new(state.clone(), window, cx));
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.prune_closed_tabs(cx);
            cx.notify();
        });
        let rail_sub = cx.subscribe(&rail, |this, _, ev: &EditorRailEvent, cx| match *ev {
            EditorRailEvent::JumpToLine(line) => {
                this.pending_jump_line = Some(line);
                cx.notify();
            }
        });
        Self {
            state,
            rail,
            review_popover,
            code_tabs: HashMap::new(),
            image_tabs: HashMap::new(),
            diff_tabs: HashMap::new(),
            settings_view: None,
            confirm_close_tab: None,
            hovered_tab: None,
            pending_jump_line: None,
            dragging_rail: false,
            _subs: vec![state_sub, rail_sub],
        }
    }

    fn finish_rail_drag(&mut self, cx: &mut Context<Self>) {
        if self.dragging_rail {
            self.dragging_rail = false;
            self.state.read(cx).persist_layout();
            cx.notify();
        }
    }

    fn handle_rail_drag(&mut self, event: &DragMoveEvent<SplitterDrag>, cx: &mut Context<Self>) {
        if event.drag(cx).kind != SplitterKind::EditorToolRail {
            return;
        }
        self.dragging_rail = true;
        let local_x = f32::from(event.event.position.x - event.bounds.origin.x);
        let panel_w = local_x - 48.0 - SPLITTER_WIDTH_PX * 0.5;
        self.state
            .update(cx, |s, cx| s.set_editor_tool_rail_width(panel_w, cx));
    }

    fn prune_closed_tabs(&mut self, cx: &mut Context<Self>) {
        let open_ids: HashSet<String> = self
            .state
            .read(cx)
            .editor_tabs
            .iter()
            .map(|t| t.id.clone())
            .collect();
        self.code_tabs.retain(|id, _| open_ids.contains(id));
        let closed_image_ids: Vec<String> = self
            .image_tabs
            .keys()
            .filter(|id| !open_ids.contains(*id))
            .cloned()
            .collect();
        for id in closed_image_ids {
            if let Some(view) = self.image_tabs.remove(&id) {
                view.update(cx, |tab, cx| tab.clear_image(cx));
            }
        }
        self.diff_tabs.retain(|id, _| open_ids.contains(id));
        if !open_ids.contains("settings") {
            self.settings_view = None;
        }
        if let Some(hovered) = &self.hovered_tab
            && !open_ids.contains(hovered)
        {
            self.hovered_tab = None;
        }
        if let Some(pending) = &self.confirm_close_tab
            && !open_ids.contains(pending)
        {
            self.confirm_close_tab = None;
        }
    }

    pub(super) fn select_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        let cursor = self
            .code_tabs
            .get(&tab_id)
            .map(|v| v.read(cx).cursor_line_col());
        self.state.update(cx, |st, cx| {
            st.active_editor_tab_id = Some(tab_id);
            if let Some(pos) = cursor {
                st.active_file_line_col = pos;
            }
            cx.notify();
        });
    }

    pub(super) fn request_close_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        let is_dirty_file =
            self.state.read(cx).editor_tabs.iter().any(|t| {
                t.id == tab_id && matches!(t.kind, EditorTabKind::File { dirty: true, .. })
            });
        if is_dirty_file {
            self.confirm_close_tab = Some(tab_id.clone());
            self.state.update(cx, |st, cx| {
                st.active_editor_tab_id = Some(tab_id);
                cx.notify();
            });
            cx.notify();
        } else {
            if self.confirm_close_tab.as_deref() == Some(tab_id.as_str()) {
                self.confirm_close_tab = None;
            }
            self.state
                .update(cx, |st, cx| st.close_editor_tab(&tab_id, cx));
        }
    }

    pub(super) fn confirm_save_and_close(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        self.confirm_close_tab = None;
        if let Some(view) = self.code_tabs.get(tab_id).cloned() {
            view.update(cx, |tab, cx| tab.save_and_close(cx));
        } else {
            self.state
                .update(cx, |st, cx| st.close_editor_tab(tab_id, cx));
        }
        cx.notify();
    }

    pub(super) fn confirm_discard_and_close(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        self.confirm_close_tab = None;
        if let Some(view) = self.code_tabs.get(tab_id).cloned() {
            view.update(cx, |tab, cx| tab.discard_and_close(cx));
        } else {
            self.state
                .update(cx, |st, cx| st.close_editor_tab(tab_id, cx));
        }
        cx.notify();
    }

    fn active_tab_element(
        &mut self,
        active_tab: Option<EditorTab>,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, ActiveTabMeta) {
        let Some(tab) = active_tab else {
            self.pending_jump_line = None;
            return (
                render_empty_state(&self.state, palette, cx),
                ActiveTabMeta::default(),
            );
        };
        let state = self.state.clone();
        match tab.kind {
            EditorTabKind::File {
                project_id,
                resource,
                ..
            } => {
                if let Some(format) = image_format_for_path(&resource.relative_path) {
                    self.pending_jump_line = None;
                    let view = self
                        .image_tabs
                        .entry(tab.id)
                        .or_insert_with(|| {
                            cx.new(|cx| ImageTabView::new(state, project_id, resource, format, cx))
                        })
                        .clone();
                    return (
                        view.into_any_element(),
                        ActiveTabMeta {
                            language: Some(format.extension()),
                            ..Default::default()
                        },
                    );
                }
                let tid = tab.id.clone();
                let view = self
                    .code_tabs
                    .entry(tab.id)
                    .or_insert_with(|| {
                        cx.new(|cx| CodeTabView::new(state, tid, project_id, resource, window, cx))
                    })
                    .clone();
                if let Some(line) = self.pending_jump_line.take() {
                    view.update(cx, |code, cx| code.go_to_line(line, window, cx));
                }
                let meta = {
                    let v = view.read(cx);
                    ActiveTabMeta {
                        language: Some(v.language()),
                        line_ending: Some(v.line_ending_label()),
                        line_col: Some(v.cursor_line_col()),
                    }
                };
                (view.into_any_element(), meta)
            }
            EditorTabKind::Diff {
                project_id,
                resource,
                ..
            } => {
                self.pending_jump_line = None;
                let tid = tab.id.clone();
                let view = self
                    .diff_tabs
                    .entry(tab.id)
                    .or_insert_with(|| {
                        cx.new(|cx| DiffTabView::new(state, tid, project_id, resource, window, cx))
                    })
                    .clone();
                (
                    view.into_any_element(),
                    ActiveTabMeta {
                        language: Some("diff"),
                        ..Default::default()
                    },
                )
            }
            EditorTabKind::Settings => {
                self.pending_jump_line = None;
                let view = self
                    .settings_view
                    .get_or_insert_with(|| cx.new(|cx| SettingsView::new(state, window, cx)))
                    .clone();
                (view.into_any_element(), ActiveTabMeta::default())
            }
        }
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dragging_rail && !cx.has_active_drag() {
            self.finish_rail_drag(cx);
        }
        let (palette, tabs, active_id, popover_mode, show_status, sidebar_collapsed) = {
            let st = self.state.read(cx);
            let mode = st
                .editor_review
                .session
                .as_ref()
                .map(|s| s.popover_mode)
                .unwrap_or(EditorChatPopoverMode::Closed);
            (
                st.palette(),
                st.editor_tabs.clone(),
                st.active_editor_tab_id.clone(),
                mode,
                st.show_editor_status_bar,
                st.sidebar_collapsed,
            )
        };

        let active_tab = active_id
            .as_deref()
            .and_then(|id| tabs.iter().find(|t| t.id == id).cloned());
        let review_bar = render_review_bar(&self.state, palette, cx);
        let tab_strip = render_tab_strip(
            &tabs,
            active_id.as_deref(),
            self.hovered_tab.as_deref(),
            palette,
            cx,
        );
        let confirm_banner = self.confirm_close_tab.clone().and_then(|pending_id| {
            tabs.iter()
                .find(|t| t.id == pending_id)
                .map(|t| render_close_confirm_banner(pending_id, t.title.clone(), palette, cx))
        });
        let (body, active_meta) = self.active_tab_element(active_tab, palette, window, cx);
        let status = show_status.then(|| render_status_bar(&self.state, active_meta, palette, cx));

        let is_docked = popover_mode == EditorChatPopoverMode::Docked;
        let is_overlay = matches!(
            popover_mode,
            EditorChatPopoverMode::Floating | EditorChatPopoverMode::Pill
        );

        let center_canvas = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(palette.card)
            .border_l_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .when_some(review_bar, |this, bar| this.child(bar))
            .child(tab_strip)
            .when_some(confirm_banner, |this, banner| this.child(banner))
            .child(div().flex_1().min_h_0().w_full().child(body))
            .when_some(status, |this, bar| this.child(bar));

        let viewport_w = f32::from(window.viewport_size().width);
        let can_drag_rail =
            !sidebar_collapsed && viewport_w >= if is_docked { 880.0 } else { 520.0 };

        h_flex()
            .id("editor-view-root")
            .size_full()
            .relative()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .overflow_hidden()
            .on_drag_move::<SplitterDrag>(cx.listener(|this, event, _, cx| {
                this.handle_rail_drag(event, cx);
            }))
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.finish_rail_drag(cx);
            }))
            .child(self.rail.clone())
            .child({
                let rail_st = self.state.clone();
                render_vertical_splitter_with_click(
                    "splitter-editor-tool-rail",
                    SplitterKind::EditorToolRail,
                    self.dragging_rail && can_drag_rail,
                    palette,
                    Some(
                        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                            rail_st.update(cx, |s, cx| {
                                s.sidebar_collapsed = !s.sidebar_collapsed;
                                cx.notify();
                            });
                        },
                    ),
                )
            })
            .child(center_canvas)
            .when(is_docked, |this| this.child(self.review_popover.clone()))
            .when(is_overlay, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom_4()
                        .right_4()
                        .child(self.review_popover.clone()),
                )
            })
    }
}

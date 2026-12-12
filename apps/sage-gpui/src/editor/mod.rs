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

use gpui::{AnyElement, Context, Entity, Subscription, Window, div, prelude::*, px};
use gpui_component::{h_flex, v_flex};
use sage_ui_model::EditorChatPopoverMode;

use crate::settings::SettingsView;
use crate::state::{EditorTab, EditorTabKind, WorkbenchState};
use crate::theme::SagePalette;

use self::code_tab::CodeTabView;
use self::diff_tab::DiffTabView;
use self::image_tab::{ImageTabView, image_format_for_path};
use self::rail::{EditorRail, EditorRailEvent};
use self::review_bar::render_review_bar;
use self::review_popover::ReviewPopover;
use self::status_bar::{render_empty_state, render_status_bar};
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
    pending_jump_line: Option<usize>,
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
            pending_jump_line: None,
            _subs: vec![state_sub, rail_sub],
        }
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
    ) -> (AnyElement, Option<&'static str>) {
        let Some(tab) = active_tab else {
            return (render_empty_state(&self.state, palette, cx), None);
        };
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
                        .entry(tab.id.clone())
                        .or_insert_with(|| {
                            cx.new(|cx| {
                                ImageTabView::new(
                                    self.state.clone(),
                                    project_id,
                                    resource,
                                    format,
                                    cx,
                                )
                            })
                        })
                        .clone();
                    return (view.into_any_element(), Some(format.extension()));
                }
                let view = self
                    .code_tabs
                    .entry(tab.id.clone())
                    .or_insert_with(|| {
                        cx.new(|cx| {
                            CodeTabView::new(
                                self.state.clone(),
                                tab.id.clone(),
                                project_id,
                                resource,
                                window,
                                cx,
                            )
                        })
                    })
                    .clone();
                if let Some(line) = self.pending_jump_line.take() {
                    view.update(cx, |code, cx| code.go_to_line(line, window, cx));
                }
                let lang = view.read(cx).language();
                (view.into_any_element(), Some(lang))
            }
            EditorTabKind::Diff {
                project_id,
                resource,
                ..
            } => {
                self.pending_jump_line = None;
                let view = self
                    .diff_tabs
                    .entry(tab.id.clone())
                    .or_insert_with(|| {
                        cx.new(|cx| {
                            DiffTabView::new(
                                self.state.clone(),
                                tab.id.clone(),
                                project_id,
                                resource,
                                window,
                                cx,
                            )
                        })
                    })
                    .clone();
                (view.into_any_element(), Some("diff"))
            }
            EditorTabKind::Settings => {
                self.pending_jump_line = None;
                let view = self
                    .settings_view
                    .get_or_insert_with(|| {
                        cx.new(|cx| SettingsView::new(self.state.clone(), window, cx))
                    })
                    .clone();
                (view.into_any_element(), None)
            }
        }
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, tabs, active_id, popover_mode, show_status) = {
            let st = self.state.read(cx);
            let mode = st
                .editor_review
                .session
                .as_ref()
                .map(|s| s.popover_mode)
                .unwrap_or(EditorChatPopoverMode::Closed);
            (
                SagePalette::for_ui_theme(st.theme),
                st.editor_tabs.clone(),
                st.active_editor_tab_id.clone(),
                mode,
                st.show_editor_status_bar,
            )
        };

        let active_tab = active_id
            .as_deref()
            .and_then(|id| tabs.iter().find(|t| t.id == id).cloned());
        let review_bar = render_review_bar(&self.state, palette, cx);
        let tab_strip = render_tab_strip(&tabs, active_id.as_deref(), palette, cx);
        let confirm_banner = self.confirm_close_tab.clone().and_then(|pending_id| {
            tabs.iter()
                .find(|t| t.id == pending_id)
                .map(|t| render_close_confirm_banner(pending_id, t.title.clone(), palette, cx))
        });
        let (body, active_lang) = self.active_tab_element(active_tab, palette, window, cx);
        let status = show_status.then(|| render_status_bar(&self.state, active_lang, palette, cx));

        let is_docked = popover_mode == EditorChatPopoverMode::Docked;
        let is_overlay = matches!(
            popover_mode,
            EditorChatPopoverMode::Floating | EditorChatPopoverMode::Pill
        );

        let center_card = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(10.0))
            .bg(palette.card)
            .border_1()
            .border_color(palette.hairline)
            .overflow_hidden()
            .when_some(review_bar, |this, bar| this.child(bar))
            .child(tab_strip)
            .when_some(confirm_banner, |this, banner| this.child(banner))
            .child(div().flex_1().min_h_0().w_full().child(body))
            .when_some(status, |this, bar| this.child(bar));

        h_flex()
            .size_full()
            .relative()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .gap(px(8.0))
            .pr(px(8.0))
            .pb(px(8.0))
            .overflow_hidden()
            .child(self.rail.clone())
            .child(center_card)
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

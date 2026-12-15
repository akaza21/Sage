//! Local splitter drag handling for `AgentView` so pointer moves only re-render `AgentView`
//! and commit once to `WorkbenchState` + SQLite on drop.

use gpui::{Context, DragMoveEvent, Entity, Focusable};
use sage_domain::chat::{AGENT_SIDEBAR_BOUNDS, MAX_SPLIT_PERCENT, MIN_SPLIT_PERCENT};

use crate::shell::splitter::{SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind};

use super::{AGENT_CENTER_MIN_PX, AgentView};
use crate::state::ICON_RAIL_PX;

impl AgentView {
    pub fn composer_snapshot(
        &self,
        secondary: bool,
        cx: &gpui::App,
    ) -> (gpui::FocusHandle, String, bool, bool) {
        let pane = if secondary {
            &self.secondary_chat
        } else {
            &self.primary_chat
        };
        let c = pane.read(cx).composer.read(cx);
        let ta = c.textarea.read(cx);
        (
            ta.focus_handle(cx),
            ta.value().to_string(),
            c.plan_mode,
            c.active_popover == Some(super::composer::ComposerPopover::Model),
        )
    }

    pub fn primary_composer_textarea(
        &self,
        cx: &gpui::App,
    ) -> Entity<gpui_component::input::TextareaState> {
        self.primary_chat
            .read(cx)
            .composer
            .read(cx)
            .textarea
            .clone()
    }

    pub(crate) fn active_composer_textarea(
        &self,
        cx: &gpui::App,
    ) -> Entity<gpui_component::input::TextareaState> {
        let secondary = {
            let s = self.state.read(cx);
            s.split_chats.as_ref().is_some_and(|sp| {
                s.active_chat_id.as_deref() == Some(sp.secondary_chat_id.as_str())
            })
        };
        let pane = if secondary {
            &self.secondary_chat
        } else {
            &self.primary_chat
        };
        pane.read(cx).composer.read(cx).textarea.clone()
    }

    pub(super) fn finish_drag(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.dragging.take() else {
            return;
        };
        match kind {
            SplitterKind::AgentSidebar => {
                if let Some(width) = self.drag_sidebar_width.take() {
                    self.state.update(cx, |s, cx| {
                        s.set_agent_sidebar_width(width, cx);
                        s.persist_layout();
                    });
                }
            }
            SplitterKind::AgentSplitChats => {
                if let Some(pct) = self.drag_split_percent.take() {
                    self.state.update(cx, |s, cx| {
                        s.set_split_percent(pct, cx);
                        s.persist_split_percent();
                    });
                }
            }
            SplitterKind::AgentRightPane => {
                if let Some(width) = self.drag_right_pane_width.take() {
                    self.state
                        .update(cx, |s, cx| s.set_agent_right_pane_width(width, cx));
                }
            }
            SplitterKind::EditorToolRail | SplitterKind::DoneTray => {}
        }
        cx.notify();
    }

    pub(super) fn handle_drag_move(
        &mut self,
        event: &DragMoveEvent<SplitterDrag>,
        cx: &mut Context<Self>,
    ) {
        let kind = event.drag(cx).kind;
        self.dragging = Some(kind);
        let bounds_w = f32::from(event.bounds.size.width).max(1.0);
        let local_x = f32::from(event.event.position.x - event.bounds.origin.x);
        match kind {
            SplitterKind::AgentSidebar => {
                if self.state.read(cx).sidebar_collapsed {
                    return;
                }
                let panel_w = (local_x - ICON_RAIL_PX - SPLITTER_WIDTH_PX * 0.5)
                    .round()
                    .clamp(
                        f32::from(AGENT_SIDEBAR_BOUNDS.0),
                        f32::from(AGENT_SIDEBAR_BOUNDS.2),
                    );
                if self
                    .drag_sidebar_width
                    .is_none_or(|prev| (prev - panel_w).abs() >= 0.5)
                {
                    self.drag_sidebar_width = Some(panel_w);
                    cx.notify();
                }
            }
            SplitterKind::AgentRightPane => {
                let raw_right = bounds_w - local_x - 8.0 - SPLITTER_WIDTH_PX * 0.5;
                let (sidebar_total, has_split) = {
                    let s = self.state.read(cx);
                    let sb = if s.sidebar_collapsed {
                        ICON_RAIL_PX
                    } else {
                        ICON_RAIL_PX + self.drag_sidebar_width.unwrap_or(s.agent_sidebar_width)
                    };
                    (sb, s.split_chats.is_some() && bounds_w >= 1080.0)
                };
                let (center_min, splitters) = if has_split {
                    (crate::state::AGENT_SPLIT_CENTER_MIN_PX, 3.0)
                } else {
                    (AGENT_CENTER_MIN_PX, 2.0)
                };
                let max_fit =
                    (bounds_w - sidebar_total - 8.0 - SPLITTER_WIDTH_PX * splitters - center_min)
                        .max(280.0);
                let clamped = raw_right.min(max_fit).round().clamp(280.0, 1200.0);
                if self
                    .drag_right_pane_width
                    .is_none_or(|prev| (prev - clamped).abs() >= 0.5)
                {
                    self.drag_right_pane_width = Some(clamped);
                    cx.notify();
                }
            }
            SplitterKind::AgentSplitChats => {
                let sidebar_total = {
                    let s = self.state.read(cx);
                    if s.sidebar_collapsed {
                        ICON_RAIL_PX + SPLITTER_WIDTH_PX
                    } else {
                        ICON_RAIL_PX
                            + self.drag_sidebar_width.unwrap_or(s.agent_sidebar_width)
                            + SPLITTER_WIDTH_PX
                    }
                };
                let chats_w = (bounds_w - sidebar_total - 8.0).max(1.0);
                let pct = (((local_x - sidebar_total) / chats_w) * 100.0)
                    .round()
                    .clamp(f32::from(MIN_SPLIT_PERCENT), f32::from(MAX_SPLIT_PERCENT))
                    as u8;
                if self.drag_split_percent != Some(pct) {
                    self.drag_split_percent = Some(pct);
                    cx.notify();
                }
            }
            SplitterKind::EditorToolRail | SplitterKind::DoneTray => {}
        }
    }
}

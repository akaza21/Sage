//! Local splitter drag handling for `AgentView` so pointer moves only re-render `AgentView`
//! and commit once to `WorkbenchState` + SQLite on drop.

use gpui::{Context, DragMoveEvent, KeyDownEvent, Window};
use sage_domain::chat::{
    AGENT_OVERVIEW_BOUNDS, AGENT_SIDEBAR_BOUNDS, MAX_SPLIT_PERCENT, MIN_SPLIT_PERCENT,
};

use crate::shell::OVERVIEW_MIN_H;
use crate::shell::splitter::{SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind};

use super::{AGENT_CENTER_MIN_PX, AgentView};

fn overview_percent(percent: f32, height: f32) -> f32 {
    let (min, _, max) = AGENT_OVERVIEW_BOUNDS;
    let least = f32::from(min).max(OVERVIEW_MIN_H * 100.0 / height.max(1.0));
    percent.max(least).min(f32::from(max))
}

impl AgentView {
    pub(super) fn move_overview_line(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = match event.keystroke.key.as_str() {
            "up" => 5.0,
            "down" => -5.0,
            _ => return,
        };
        let percent = self.state.read(cx).agent_overview_percent + step;
        let height = f32::from(window.viewport_size().height);
        self.dragging = Some(SplitterKind::AgentOverview);
        self.drag_overview_percent = Some(overview_percent(percent, height));
        self.finish_drag(cx);
        cx.stop_propagation();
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
            SplitterKind::AgentOverview => {
                if let Some(percent) = self.drag_overview_percent.take() {
                    self.state.update(cx, |s, cx| {
                        s.agent_overview_percent = percent;
                        s.persist_layout();
                        cx.notify();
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
                    self.state.update(cx, |s, cx| {
                        s.set_agent_right_pane_width(width, cx);
                        s.persist_layout();
                    });
                }
            }
            SplitterKind::EditorToolRail
            | SplitterKind::EditorPanel
            | SplitterKind::EditorSides => {}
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
                let panel_w = (local_x - SPLITTER_WIDTH_PX * 0.5).round().clamp(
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
            SplitterKind::AgentOverview => {
                let from_bottom = f32::from(event.bounds.bottom() - event.event.position.y);
                let height = f32::from(event.bounds.size.height) - 8.0 - SPLITTER_WIDTH_PX;
                let from_line = from_bottom - 8.0 - SPLITTER_WIDTH_PX * 0.5;
                let percent = overview_percent(from_line * 100.0 / height.max(1.0), height);
                if self.drag_overview_percent != Some(percent) {
                    self.drag_overview_percent = Some(percent);
                    cx.notify();
                }
            }
            SplitterKind::AgentRightPane => {
                let raw_right = bounds_w - local_x - 8.0 - SPLITTER_WIDTH_PX * 0.5;
                let (sidebar_total, has_split) = {
                    let s = self.state.read(cx);
                    let sb = if s.sidebar_collapsed {
                        0.0
                    } else {
                        self.drag_sidebar_width.unwrap_or(s.agent_sidebar_width)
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
                        SPLITTER_WIDTH_PX
                    } else {
                        self.drag_sidebar_width.unwrap_or(s.agent_sidebar_width) + SPLITTER_WIDTH_PX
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
            SplitterKind::EditorToolRail
            | SplitterKind::EditorPanel
            | SplitterKind::EditorSides => {}
        }
    }
}

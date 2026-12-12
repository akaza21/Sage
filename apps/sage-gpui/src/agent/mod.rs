//! Agent Mode GPUI seam: sidebar, bounded 1-2 split chat panes, composer, and right pane.

mod chat_pane;
mod composer;
mod right_pane;
mod sidebar;
mod widgets;

use gpui::{
    Context, DragMoveEvent, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div, prelude::*, px,
};
use gpui_component::h_flex;
use sage_domain::chat::DEFAULT_SPLIT_PERCENT;
use sage_domain::harness::HarnessBrand;

use crate::shell::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_vertical_splitter,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use self::chat_pane::ChatPane;
pub use self::chat_pane::{
    ApprovalOptionSpec, FollowBottomState, build_approval_options, format as transcript_format,
};
use self::right_pane::AgentRightPane;
use self::sidebar::AgentSidebar;
pub(crate) use self::widgets::{
    PlanCardProps, render_failure_banner, render_plan_card, render_tool_row,
};

const ICON_RAIL_PX: f32 = 48.0;
const SIDEBAR_NARROW_CAP_PX: f32 = 256.0;
const AGENT_CENTER_MIN_PX: f32 = 320.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChatSlot {
    Primary,
    Secondary,
}

impl ChatSlot {
    pub(super) const fn tag(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
        }
    }
}

pub(super) fn resolve_slot_chat_id(state: &WorkbenchState, slot: ChatSlot) -> Option<String> {
    match (&state.split_chats, slot) {
        (Some(split), ChatSlot::Primary) => Some(split.primary_chat_id.clone()),
        (Some(split), ChatSlot::Secondary) => Some(split.secondary_chat_id.clone()),
        (None, ChatSlot::Primary) => state.active_chat_id.clone(),
        (None, ChatSlot::Secondary) => None,
    }
}

pub(super) fn brand_color(brand: Option<HarnessBrand>, palette: &SagePalette) -> Hsla {
    match brand {
        Some(HarnessBrand::Claude) => palette.brand_claude,
        Some(HarnessBrand::Codex) => palette.brand_codex,
        Some(HarnessBrand::Antigravity) => palette.brand_antigravity,
        Some(HarnessBrand::Pi) => palette.brand_pi,
        Some(HarnessBrand::OpenCode) => palette.accent,
        None => palette.text_muted,
    }
}

/// Root Agent Mode workspace: Project/Chat sidebar | 1-2 Chat panes | optional Right pane.
pub struct AgentView {
    pub state: Entity<WorkbenchState>,
    sidebar: Entity<AgentSidebar>,
    primary_chat: Entity<ChatPane>,
    secondary_chat: Entity<ChatPane>,
    right_pane: Entity<AgentRightPane>,
    dragging: Option<SplitterKind>,
    _subscriptions: Vec<Subscription>,
}

impl AgentView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|cx| AgentSidebar::new(state.clone(), window, cx));
        let primary_chat = cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Primary, window, cx));
        let secondary_chat =
            cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Secondary, window, cx));
        let right_pane = cx.new(|cx| AgentRightPane::new(state.clone(), window, cx));

        let sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            sidebar,
            primary_chat,
            secondary_chat,
            right_pane,
            dragging: None,
            _subscriptions: vec![sub],
        }
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.dragging.take() else {
            return;
        };
        match kind {
            SplitterKind::AgentSidebar => self.state.read(cx).persist_layout(),
            SplitterKind::AgentSplitChats => self.state.read(cx).persist_split_percent(),
            SplitterKind::AgentRightPane | SplitterKind::EditorToolRail => {}
        }
        cx.notify();
    }

    fn handle_drag_move(&mut self, event: &DragMoveEvent<SplitterDrag>, cx: &mut Context<Self>) {
        let kind = event.drag(cx).kind;
        self.dragging = Some(kind);
        let bounds_w = f32::from(event.bounds.size.width).max(1.0);
        let local_x = f32::from(event.event.position.x - event.bounds.origin.x);
        match kind {
            SplitterKind::AgentSidebar => {
                let panel_w = local_x - ICON_RAIL_PX - SPLITTER_WIDTH_PX * 0.5;
                self.state
                    .update(cx, |s, cx| s.set_agent_sidebar_width(panel_w, cx));
            }
            SplitterKind::AgentRightPane => {
                let raw_right = bounds_w - local_x - 8.0 - SPLITTER_WIDTH_PX * 0.5;
                let sidebar_total = {
                    let s = self.state.read(cx);
                    if s.sidebar_collapsed {
                        ICON_RAIL_PX
                    } else {
                        ICON_RAIL_PX + s.agent_sidebar_width
                    }
                };
                let max_fit = (bounds_w
                    - sidebar_total
                    - 8.0
                    - SPLITTER_WIDTH_PX * 2.0
                    - AGENT_CENTER_MIN_PX)
                    .max(280.0);
                self.state.update(cx, |s, cx| {
                    s.set_agent_right_pane_width(raw_right.min(max_fit), cx)
                });
            }
            SplitterKind::AgentSplitChats => {
                let sidebar_total = {
                    let s = self.state.read(cx);
                    if s.sidebar_collapsed {
                        ICON_RAIL_PX + SPLITTER_WIDTH_PX
                    } else {
                        ICON_RAIL_PX + s.agent_sidebar_width + SPLITTER_WIDTH_PX
                    }
                };
                let chats_w = (bounds_w - sidebar_total - 8.0).max(1.0);
                let pct = (((local_x - sidebar_total) / chats_w) * 100.0).round() as u8;
                self.state.update(cx, |s, cx| s.set_split_percent(pct, cx));
            }
            SplitterKind::EditorToolRail => {}
        }
    }
}

impl Render for AgentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dragging.is_some() && !cx.has_active_drag() {
            self.finish_drag(cx);
        }
        let viewport_w = f32::from(window.viewport_size().width);
        let narrow = viewport_w < 1080.0;
        let (
            palette,
            collapsed,
            panel_w,
            split_pct,
            has_split,
            right_open,
            right_expanded,
            right_w,
        ) = {
            let s = self.state.read(cx);
            let split = s.split_chats.is_some() && !narrow;
            let expanded = s.right_pane_open && s.right_pane_expanded && !split;
            let right = s.right_pane_open && !split && (!narrow || expanded);
            let pct = s
                .split_chats
                .as_ref()
                .map(|sp| sp.split_percent)
                .unwrap_or(DEFAULT_SPLIT_PERCENT);
            (
                SagePalette::for_ui_theme(s.theme),
                s.sidebar_collapsed,
                s.agent_sidebar_width,
                pct,
                split,
                right,
                expanded,
                s.resolved_agent_right_pane_width(viewport_w),
            )
        };

        let sidebar_w = if collapsed {
            ICON_RAIL_PX
        } else if viewport_w < 960.0 {
            ICON_RAIL_PX + panel_w.min(SIDEBAR_NARROW_CAP_PX)
        } else {
            ICON_RAIL_PX + panel_w
        };
        let joined_right = right_open && !right_expanded;
        let max_right =
            (viewport_w - sidebar_w - 8.0 - SPLITTER_WIDTH_PX * 2.0 - AGENT_CENTER_MIN_PX)
                .max(280.0);
        let effective_right_w = right_w.min(max_right);

        let chat_card = |child: gpui::AnyElement, join_right: bool| {
            let card = div()
                .h_full()
                .min_w_0()
                .bg(palette.card)
                .border_1()
                .border_color(palette.card_edge)
                .overflow_hidden()
                .child(child);
            if join_right {
                card.rounded_l(px(12.0))
            } else {
                card.rounded(px(12.0))
            }
        };

        let mut root = h_flex()
            .id("agent-view-root")
            .size_full()
            .overflow_hidden()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .pr(px(8.0))
            .pb(px(8.0))
            .on_drag_move::<SplitterDrag>(cx.listener(|this, event, _, cx| {
                this.handle_drag_move(event, cx);
            }))
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.finish_drag(cx);
            }))
            .child(
                div()
                    .w(px(sidebar_w))
                    .flex_shrink_0()
                    .h_full()
                    .child(self.sidebar.clone()),
            );

        if collapsed || viewport_w < 960.0 {
            root = root.child(div().w(px(SPLITTER_WIDTH_PX)).flex_shrink_0().h_full());
        } else {
            root = root.child(render_vertical_splitter(
                "splitter-agent-sidebar",
                SplitterKind::AgentSidebar,
                self.dragging == Some(SplitterKind::AgentSidebar),
                palette,
            ));
        }

        if !right_expanded {
            if has_split {
                let primary_grow = f32::from(split_pct);
                let secondary_grow = f32::from(100u8.saturating_sub(split_pct).max(1));
                root = root
                    .child(
                        chat_card(self.primary_chat.clone().into_any_element(), false)
                            .flex_grow(primary_grow)
                            .flex_basis(px(0.0)),
                    )
                    .child(render_vertical_splitter(
                        "splitter-agent-split",
                        SplitterKind::AgentSplitChats,
                        self.dragging == Some(SplitterKind::AgentSplitChats),
                        palette,
                    ))
                    .child(
                        chat_card(self.secondary_chat.clone().into_any_element(), false)
                            .flex_grow(secondary_grow)
                            .flex_basis(px(0.0)),
                    );
            } else {
                root = root.child(
                    chat_card(self.primary_chat.clone().into_any_element(), joined_right).flex_1(),
                );
            }
        }

        if joined_right {
            root = root.child(render_vertical_splitter(
                "splitter-agent-right-pane",
                SplitterKind::AgentRightPane,
                self.dragging == Some(SplitterKind::AgentRightPane),
                palette,
            ));
        }

        if right_open {
            let right_card = div()
                .h_full()
                .bg(palette.card)
                .border_1()
                .border_color(palette.card_edge)
                .overflow_hidden()
                .child(self.right_pane.clone());
            let right_card = if right_expanded {
                right_card.rounded(px(12.0)).flex_1().min_w_0()
            } else {
                right_card
                    .rounded_r(px(12.0))
                    .w(px(effective_right_w))
                    .flex_shrink_0()
            };
            root = root.child(right_card);
        }

        root
    }
}

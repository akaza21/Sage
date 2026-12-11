//! Agent Mode GPUI seam: sidebar, bounded 1-2 split chat panes, composer, and right pane.

mod chat_pane;
mod composer;
mod right_pane;
mod sidebar;

use gpui::{
    Context, Entity, FontWeight, Hsla, IntoElement, ParentElement, Render, Styled, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{PlanEntry, PlanEntryState, ToolPresentation};
use sage_domain::harness::HarnessBrand;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use self::chat_pane::ChatPane;
use self::right_pane::AgentRightPane;
use self::sidebar::AgentSidebar;

const SIDEBAR_EXPANDED_PX: f32 = 304.0;
const SIDEBAR_NARROW_PX: f32 = 256.0;
const SIDEBAR_COLLAPSED_PX: f32 = 48.0;
const RIGHT_PANE_WIDTH_PX: f32 = 440.0;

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

pub(super) fn render_plan_card(entries: &[PlanEntry], palette: &SagePalette) -> impl IntoElement {
    let mut card = v_flex()
        .p(px(10.0))
        .gap(px(5.0))
        .rounded(px(8.0))
        .bg(palette.raised)
        .border_1()
        .border_color(palette.hairline)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child("Plan"),
        );
    for e in entries {
        let (icon, color) = match e.state {
            PlanEntryState::Completed => (IconName::CircleCheck, palette.success),
            PlanEntryState::InProgress => (IconName::LoaderCircle, palette.accent),
            PlanEntryState::Failed => (IconName::CircleX, palette.danger),
            PlanEntryState::Pending | PlanEntryState::Skipped => {
                (IconName::Square, palette.text_muted)
            }
        };
        card = card.child(
            h_flex()
                .gap(px(6.0))
                .child(Icon::new(icon).size(px(12.0)).text_color(color))
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(e.label.as_str().to_owned()),
                ),
        );
    }
    card
}

pub(super) fn render_tool_row(
    p: &ToolPresentation,
    state: Option<ToolState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let (kind, label) = match p {
        ToolPresentation::Read { label, .. } => ("Read", label.as_str()),
        ToolPresentation::Edit { label, .. } => ("Edit", label.as_str()),
        ToolPresentation::Delete { label, .. } => ("Delete", label.as_str()),
        ToolPresentation::Move { label, .. } => ("Move", label.as_str()),
        ToolPresentation::Search { label, .. } => ("Search", label.as_str()),
        ToolPresentation::Execute { label, .. } => ("Run", label.as_str()),
        ToolPresentation::Fetch { label, .. } => ("Fetch", label.as_str()),
        ToolPresentation::WebSearch { label } => ("Web", label.as_str()),
        ToolPresentation::ImageView { label, .. } => ("Image", label.as_str()),
        ToolPresentation::Think { label, .. } => ("Think", label.as_str()),
        ToolPresentation::SwitchMode { label, .. } => ("Mode", label.as_str()),
        ToolPresentation::Mcp { label, .. } => ("MCP", label.as_str()),
        ToolPresentation::Subagent { label, .. } => ("Agent", label.as_str()),
        ToolPresentation::Other { label, .. } => ("Tool", label.as_str()),
    };
    let (badge, color) = match state {
        Some(ToolState::Completed) => ("done", palette.success),
        Some(ToolState::Failed) => ("failed", palette.danger),
        Some(ToolState::InProgress | ToolState::Pending) => ("running", palette.accent),
        Some(ToolState::WaitingForApproval) => ("approval", palette.warning),
        Some(ToolState::Declined | ToolState::Cancelled) => ("stopped", palette.text_muted),
        None => ("", palette.text_muted),
    };
    h_flex()
        .px(px(10.0))
        .py(px(4.0))
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.accent_text)
                .child(kind),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(label.to_owned()),
        )
        .when(!badge.is_empty(), |d| {
            d.child(div().text_size(px(10.0)).text_color(color).child(badge))
        })
}

pub(super) fn render_failure_banner(
    message: &str,
    hint: Option<&str>,
    palette: &SagePalette,
) -> impl IntoElement {
    v_flex()
        .p(px(10.0))
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(palette.danger_surface)
        .border_1()
        .border_color(palette.danger)
        .child(
            h_flex()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(14.0))
                        .text_color(palette.danger),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.danger)
                        .child(message.to_owned()),
                ),
        )
        .when_some(hint, |d, h| {
            d.child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(h.to_owned()),
            )
        })
}

/// Root Agent Mode workspace: Project/Chat sidebar | 1-2 Chat panes | optional Right pane.
pub struct AgentView {
    pub state: Entity<WorkbenchState>,
    sidebar: Entity<AgentSidebar>,
    primary_chat: Entity<ChatPane>,
    secondary_chat: Entity<ChatPane>,
    right_pane: Entity<AgentRightPane>,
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
            _subscriptions: vec![sub],
        }
    }
}

impl Render for AgentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_w = window.viewport_size().width;
        let narrow = viewport_w < px(1080.0);
        let (palette, collapsed, has_split, right_open, right_expanded) = {
            let s = self.state.read(cx);
            let split = s.split_chats.is_some() && !narrow;
            let expanded = s.right_pane_open && s.right_pane_expanded && !split;
            let right = s.right_pane_open && !split && (!narrow || expanded);
            (
                SagePalette::for_ui_theme(s.theme),
                s.sidebar_collapsed,
                split,
                right,
                expanded,
            )
        };

        let sidebar_w = if collapsed {
            px(SIDEBAR_COLLAPSED_PX)
        } else if viewport_w < px(960.0) {
            px(SIDEBAR_NARROW_PX)
        } else {
            px(SIDEBAR_EXPANDED_PX)
        };

        let inset_card = |child: gpui::AnyElement| {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .overflow_hidden()
                .child(child)
        };

        let mut root = h_flex()
            .size_full()
            .overflow_hidden()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .gap(px(8.0))
            .pr(px(8.0))
            .pb(px(8.0))
            .child(
                div()
                    .w(sidebar_w)
                    .flex_shrink_0()
                    .h_full()
                    .child(self.sidebar.clone()),
            );

        if !right_expanded {
            root = root.child(inset_card(self.primary_chat.clone().into_any_element()));
            if has_split {
                root = root.child(inset_card(self.secondary_chat.clone().into_any_element()));
            }
        }

        if right_open {
            let right_card = div()
                .h_full()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .overflow_hidden()
                .child(self.right_pane.clone());
            root = root.child(if right_expanded {
                right_card.flex_1().min_w_0()
            } else {
                right_card.w(px(RIGHT_PANE_WIDTH_PX)).flex_shrink_0()
            });
        }

        root
    }
}

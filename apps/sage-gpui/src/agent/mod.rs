//! Agent Mode GPUI seam: sidebar, bounded 1-2 split chat panes, composer, and right pane.

pub(crate) mod chat_pane;
mod composer;
mod drag;
mod right_pane;
mod sidebar;
mod widgets;

use gpui::{
    Context, Entity, Focusable, Hsla, InteractiveElement as _, IntoElement, ParentElement, Render,
    Styled, Subscription, Window, div, prelude::*, px,
};
use gpui_component::h_flex;
use sage_domain::chat::{DEFAULT_SPLIT_PERCENT, WorkbenchWindowMode};
use sage_domain::harness::HarnessBrand;

use crate::shell::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_vertical_splitter,
    render_vertical_splitter_with_click,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use self::chat_pane::ChatPane;
pub use self::chat_pane::{
    ApprovalOptionSpec, FollowBottomState, annotations, build_approval_options,
    build_user_input_answers, display_prefs as transcript_display_prefs,
    format as transcript_format, selectable_md,
};
pub use self::composer::composer_bar_harnesses;
pub use self::composer::dispatch::resolve_composer_slash_commands;
pub use self::composer::ranked_slash_entries;
use self::right_pane::AgentRightPane;
pub use self::right_pane::artifact_model as artifact_surface;
pub(crate) use self::right_pane::collect_chat_artifacts;
use self::sidebar::AgentSidebar;
pub(crate) use self::widgets::{render_failure_banner, render_tool_row};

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

pub(crate) fn brand_color(brand: Option<HarnessBrand>, palette: &SagePalette) -> Hsla {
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
    pub(super) dragging: Option<SplitterKind>,
    pub(super) drag_sidebar_width: Option<f32>,
    pub(super) drag_right_pane_width: Option<f32>,
    pub(super) drag_split_percent: Option<u8>,
    was_agent_mode: bool,
    _subscriptions: Vec<Subscription>,
}

impl AgentView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|cx| AgentSidebar::new(state.clone(), window, cx));
        let primary_chat = cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Primary, window, cx));
        let secondary_chat =
            cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Secondary, window, cx));
        let right_pane = cx.new(|cx| AgentRightPane::new(state.clone(), window, cx));
        let was_agent_mode = state.read(cx).window_mode == WorkbenchWindowMode::Agent;

        let sub = cx.observe(&state, |this, state, cx| {
            let in_agent = state.read(cx).window_mode == WorkbenchWindowMode::Agent;
            if in_agent {
                this.was_agent_mode = true;
                cx.notify();
            } else if this.was_agent_mode {
                this.was_agent_mode = false;
            }
        });
        Self {
            state,
            sidebar,
            primary_chat,
            secondary_chat,
            right_pane,
            dragging: None,
            drag_sidebar_width: None,
            drag_right_pane_width: None,
            drag_split_percent: None,
            was_agent_mode,
            _subscriptions: vec![sub],
        }
    }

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
            c.active_popover == Some(self::composer::ComposerPopover::Model),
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
            right_drawer,
            right_w,
        ) = {
            let s = self.state.read(cx);
            let split = s.split_chats.is_some() && !narrow;
            let expanded = s.right_pane_open && s.right_pane_expanded && !split;
            let drawer = s.right_pane_open && !expanded && (narrow || split);
            let right = s.right_pane_open;
            let pct = s
                .split_chats
                .as_ref()
                .map(|sp| sp.split_percent)
                .unwrap_or(DEFAULT_SPLIT_PERCENT);
            (
                s.palette(),
                s.sidebar_collapsed,
                self.drag_sidebar_width.unwrap_or(s.agent_sidebar_width),
                self.drag_split_percent.unwrap_or(pct),
                split,
                right,
                expanded,
                drawer,
                self.drag_right_pane_width
                    .unwrap_or_else(|| s.resolved_agent_right_pane_width(viewport_w)),
            )
        };

        let sidebar_w = if collapsed {
            ICON_RAIL_PX
        } else if viewport_w < 960.0 {
            ICON_RAIL_PX + panel_w.min(SIDEBAR_NARROW_CAP_PX)
        } else {
            ICON_RAIL_PX + panel_w
        };
        let joined_right = right_open && !right_expanded && !right_drawer;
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
            .relative()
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

        let toggle_side_st = self.state.clone();
        if collapsed || viewport_w < 960.0 {
            root = root.child(render_vertical_splitter_with_click(
                "splitter-agent-sidebar",
                SplitterKind::AgentSidebar,
                false,
                palette,
                Some(
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                        toggle_side_st.update(cx, |s, cx| {
                            s.sidebar_collapsed = !s.sidebar_collapsed;
                            cx.notify();
                        });
                    },
                ),
            ));
        } else {
            root = root.child(render_vertical_splitter_with_click(
                "splitter-agent-sidebar",
                SplitterKind::AgentSidebar,
                self.dragging == Some(SplitterKind::AgentSidebar),
                palette,
                Some(
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                        toggle_side_st.update(cx, |s, cx| {
                            s.sidebar_collapsed = !s.sidebar_collapsed;
                            cx.notify();
                        });
                    },
                ),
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
            let toggle_right_st = self.state.clone();
            root = root.child(render_vertical_splitter_with_click(
                "splitter-agent-right-pane",
                SplitterKind::AgentRightPane,
                self.dragging == Some(SplitterKind::AgentRightPane),
                palette,
                Some(
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                        toggle_right_st.update(cx, |s, cx| {
                            s.set_right_pane(false, false, cx);
                        });
                    },
                ),
            ));
        }

        if right_open && !right_drawer {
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

        if right_drawer {
            let drawer_w = right_w.min((viewport_w - ICON_RAIL_PX - 24.0).max(320.0));
            root = root.child(
                div()
                    .id("agent-right-drawer")
                    .absolute()
                    .top_0()
                    .bottom(px(8.0))
                    .right(px(8.0))
                    .w(px(drawer_w))
                    .rounded(px(12.0))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .shadow_lg()
                    .overflow_hidden()
                    .occlude()
                    .child(self.right_pane.clone()),
            );
        }

        root
    }
}

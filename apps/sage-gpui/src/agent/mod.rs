//! Agent Mode GPUI seam: sidebar, bounded 1-2 split chat panes, composer, and right pane.

pub(crate) mod chat_pane;
mod composer;
mod drag;
mod error_banner;
mod right_pane;
mod sidebar;
mod widgets;

use gpui::{
    Context, Entity, Focusable, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement, Render, Styled, Subscription, Window, div, hsla, prelude::*, px,
};
use gpui_component::h_flex;
use sage_domain::chat::{DEFAULT_SPLIT_PERCENT, WorkbenchWindowMode};
use sage_domain::harness::HarnessBrand;

use crate::shell::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_vertical_splitter,
    render_vertical_splitter_with_click,
};
use crate::state::{AgentRightPaneMode, WorkbenchState, resolve_agent_layout};
use crate::terminal::TerminalDock;
use crate::theme::SagePalette;

use self::chat_pane::ChatPane;
pub use self::chat_pane::{
    ApprovalOptionSpec, CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX,
    CODE_BLOCK_HORIZONTAL_PADDING_PX, CodeBlockCornerColors, EarlierPageEntry, EarlierTurnsState,
    FollowBottomState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES, MAX_FIND_PARSE_CACHE,
    MAX_UNLOADED_NEWER_CURSORS, PendingScrollRestore, RenderedFindRegistry,
    UnmountedFindParseCache, UserBubbleSegment, annotations, build_approval_options,
    build_user_input_answers, chat_text_view_style, code_block_corner_colors,
    compute_scroll_offset_after_top_change, count_loaded_turns_find_matches,
    count_user_bubble_find_matches, display_prefs as transcript_display_prefs,
    effective_shell_command_and_input, effective_shell_label, error_format,
    format as transcript_format, format_resolved_approval_summary, md_links,
    parse_user_bubble_segments, selectable_md, should_reattach_live_for_activity,
};
pub use self::composer::dispatch::resolve_composer_slash_commands;
pub use self::composer::{
    FooterLayoutSpec, composer_bar_harnesses, ranked_slash_entries, resolve_footer_layout,
    split_voice_display_segments, voice_active_word_color,
};
use self::error_banner::{TurnErrorBannerProps, render_turn_error_banner};
use self::right_pane::AgentRightPane;
pub use self::right_pane::artifact_model as artifact_surface;
pub(crate) use self::right_pane::collect_chat_artifacts;
pub use self::right_pane::is_safe_external_open_path;
use self::sidebar::AgentSidebar;
pub use self::sidebar::{
    InboxBucketStabilizer, InboxStatusBucket, classify_chat_bucket, equalizer_bar_frames,
    is_chat_unread, is_empty_unsent_draft,
};
pub(crate) use self::widgets::{render_calm_banner_strip, render_calm_error_card, render_tool_row};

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
    pub fn new(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar = cx.new(|cx| AgentSidebar::new(state.clone(), window, cx));
        let primary_chat = cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Primary, window, cx));
        let secondary_chat =
            cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Secondary, window, cx));
        let right_pane = cx.new(|cx| AgentRightPane::new(state.clone(), terminal_dock, window, cx));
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
        let (
            palette,
            collapsed,
            panel_w,
            split_pct,
            persisted_split,
            active_in_secondary,
            right_open,
            right_expanded_req,
            right_w,
        ) = {
            let s = self.state.read(cx);
            let split = s.split_chats.is_some();
            let in_sec = s.split_chats.as_ref().is_some_and(|sp| {
                s.active_chat_id.as_deref() == Some(sp.secondary_chat_id.as_str())
            });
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
                in_sec,
                s.right_pane_open,
                s.right_pane_open && s.right_pane_expanded,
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
        let layout_plan = resolve_agent_layout(
            viewport_w,
            sidebar_w,
            SPLITTER_WIDTH_PX,
            right_open,
            right_expanded_req,
            persisted_split,
            right_w,
        );
        let has_split = layout_plan.show_split;
        let right_mode = layout_plan.right_mode;
        let right_expanded = matches!(right_mode, AgentRightPaneMode::Expanded);
        self.state
            .read(cx)
            .split_temporarily_collapsed
            .set(persisted_split && !has_split);
        let joined_right = matches!(right_mode, AgentRightPaneMode::Inline { .. });

        let chat_card = |child: gpui::AnyElement| {
            div()
                .h_full()
                .min_w_0()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .overflow_hidden()
                .child(child)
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
                        chat_card(self.primary_chat.clone().into_any_element())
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
                        chat_card(self.secondary_chat.clone().into_any_element())
                            .flex_grow(secondary_grow)
                            .flex_basis(px(0.0)),
                    );
            } else {
                // S-111: keep each split pane bound to its own chat so collapsing/restoring a split
                // never swaps `last_chat_id` or wipes expanded turns, scroll, Find, or approval text.
                let active_pane = if active_in_secondary {
                    self.secondary_chat.clone()
                } else {
                    self.primary_chat.clone()
                };
                root = root.child(chat_card(active_pane.into_any_element()).flex_1());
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

        if matches!(
            right_mode,
            AgentRightPaneMode::Expanded | AgentRightPaneMode::Inline { .. }
        ) {
            let right_card = div()
                .h_full()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .overflow_hidden()
                .child(self.right_pane.clone());
            let right_card = match right_mode {
                AgentRightPaneMode::Expanded => right_card.flex_1().min_w_0(),
                AgentRightPaneMode::Inline { width } => right_card.w(px(width)).flex_shrink_0(),
                _ => unreachable!(),
            };
            root = root.child(right_card);
        }

        if let AgentRightPaneMode::OverlaySheet { width } = right_mode {
            let dismiss_st = self.state.clone();
            let scrim_alpha = if palette.is_dark { 0.48 } else { 0.24 };
            root = root.child(
                div()
                    .id("agent-right-drawer-scrim")
                    .absolute()
                    .inset_0()
                    .bg(hsla(0.0, 0.0, 0.0, scrim_alpha))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        dismiss_st.update(cx, |s, cx| s.set_right_pane(false, false, cx));
                    })
                    .child(
                        div()
                            .id("agent-right-drawer")
                            .absolute()
                            .top_0()
                            .bottom(px(8.0))
                            .right(px(8.0))
                            .w(px(width))
                            .rounded(px(10.0))
                            .bg(palette.card)
                            .border_1()
                            .border_color(palette.hairline_strong)
                            .shadow_lg()
                            .overflow_hidden()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(self.right_pane.clone()),
                    ),
            );
        }

        root
    }
}

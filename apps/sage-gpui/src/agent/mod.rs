//! Agent Mode GPUI seam: thread sidebar, bounded 1-2 split chat panes, composer, and right pane.

mod chat_actions;
mod chat_brand;
pub(crate) mod chat_pane;
mod composer;
mod composer_access;
mod drag;
mod error_banner;
mod right_pane;
mod sidebar;
mod thread_sidebar;
mod widgets;

use gpui::{
    Context, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement,
    Render, StyleRefinement, Styled, Subscription, Window, div, hsla, prelude::*, px,
};
use gpui_component::h_flex;
use sage_domain::chat::{DEFAULT_SPLIT_PERCENT, WorkbenchWindowMode};
use sage_domain::harness::HarnessBrand;

use crate::shell::OverviewPanel;
use crate::shell::splitter::{
    SplitterDrag, SplitterKind, render_vertical_splitter, render_vertical_splitter_with_click,
};
use crate::state::{AgentRightPaneMode, DRAFT_CHAT_KEY, NEW_THREAD_KEY, WorkbenchState};
use crate::terminal::TerminalDock;
use crate::theme::SagePalette;
use crate::ui::cached_unless_screen_reader;

pub(crate) use self::chat_actions::{
    archive_chat_with_undo, archived_place, confirm_delete_label, create_chat_in_project,
    delete_archived_chat_confirmed, deleted_message, format_relative_age, mark_chat_unread_action,
    open_chat_to_side_in_project, remove_project_with_cleanup, restore_archived_chat,
    toggle_pin_chat,
};
pub(crate) use self::chat_brand::{binding_brand, chat_brands, resolve_chat_brand};
pub(crate) use self::chat_pane::ChatPane;
pub use self::chat_pane::{
    ApprovalOptionSpec, CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX,
    CODE_BLOCK_HORIZONTAL_PADDING_PX, CodeBlockCornerColors, EarlierPageEntry, EarlierTurnsState,
    FollowBottomState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES, MAX_FIND_PARSE_CACHE,
    MAX_INLINE_SUBAGENT_CRUMBS, MAX_UNLOADED_NEWER_CURSORS, PendingScrollRestore,
    ProjectedChildTranscript, RenderedFindRegistry, SUBAGENT_PAGE_TURNS, UnmountedFindParseCache,
    UserBubbleSegment, annotations, artifact_card, build_approval_options,
    build_user_input_answers, chat_text_view_style, code_block_corner_colors,
    compute_breadcrumb_crumbs, compute_scroll_offset_after_top_change,
    count_loaded_turns_find_matches, count_user_bubble_find_matches,
    display_prefs as transcript_display_prefs, effective_shell_command_and_input,
    effective_shell_label, error_format, format as transcript_format,
    format_resolved_approval_summary, md_links, parse_user_bubble_segments,
    project_child_transcript_chunks, selectable_md, should_reattach_live_for_activity,
    turn_actions::{TurnActionInput, TurnMessageActions, resolve_turn_message_actions},
};
pub(crate) use self::chat_pane::{STARTER_PROMPTS, Summary, SummaryBox, render_question_url_row};
pub(crate) use self::composer::ComposerView;
pub(crate) use self::composer::context_popover::{chat_context_usage, render_context_ring};
pub use self::composer::dispatch::resolve_composer_slash_commands;
pub use self::composer::outdated_banner::{OutdatedHarnessPrompt, outdated_harness_prompt_for};
pub use self::composer::{
    FooterLayoutSpec, composer_bar_harnesses, ranked_slash_entries, resolve_footer_layout,
    split_voice_display_segments, voice_active_word_color,
};
use self::error_banner::{TurnErrorBannerProps, render_turn_error_banner};
pub use self::right_pane::AgentRightPane;
pub mod artifact_surface {
    pub use super::right_pane::artifact_catalog::*;
    pub use super::right_pane::artifact_model::*;
    pub use super::right_pane::artifact_sync::extract_older_turn_artifacts;
    pub(crate) use super::right_pane::artifact_sync::{
        load_db_artifacts_and_annotations, scan_older_page_artifacts,
    };
}
use self::thread_sidebar::ThreadSidebar;
pub(crate) use self::thread_sidebar::{agent_name, focusable_row, thread_agent, thread_mark};
pub(crate) use self::widgets::{render_calm_banner_strip, render_calm_error_card};

const AGENT_CENTER_MIN_PX: f32 = 320.0;
pub(crate) const EDITOR_CHAT_WIDTH: f32 = 340.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatSlot {
    Primary,
    Secondary,
    NewThread,
    Editor,
    /// Read-only host for the active right-pane Subagent tab (never owns a chat or composer).
    RightSubagent,
}

impl ChatSlot {
    pub(super) const fn tag(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::NewThread => "new-thread",
            Self::Editor => "editor",
            Self::RightSubagent => "subagent",
        }
    }

    pub(super) fn is_on_screen(self, state: &WorkbenchState) -> bool {
        match self {
            Self::Editor => state.shows_editor_chat(),
            _ => state.window_mode == WorkbenchWindowMode::Agent,
        }
    }
}

pub(super) fn resolve_slot_chat_id(state: &WorkbenchState, slot: ChatSlot) -> Option<String> {
    match (&state.split_chats, slot) {
        (_, ChatSlot::Editor) => state.editor_chat().map(|(chat_id, _)| chat_id.to_owned()),
        (Some(split), ChatSlot::Primary) => Some(split.primary_chat_id.clone()),
        (Some(split), ChatSlot::Secondary) => Some(split.secondary_chat_id.clone()),
        (None, ChatSlot::Primary) => state.active_chat_id.clone(),
        (_, ChatSlot::NewThread | ChatSlot::RightSubagent) | (None, ChatSlot::Secondary) => None,
    }
}

pub(super) fn slot_chat_key(state: &WorkbenchState, slot: ChatSlot) -> String {
    let unsent = if slot == ChatSlot::NewThread {
        NEW_THREAD_KEY
    } else {
        DRAFT_CHAT_KEY
    };
    resolve_slot_chat_id(state, slot).unwrap_or_else(|| unsent.to_owned())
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

/// Root Agent Mode workspace: Thread sidebar | 1-2 Chat panes | optional Right pane.
pub struct AgentView {
    pub state: Entity<WorkbenchState>,
    sidebar: Entity<ThreadSidebar>,
    overview: Entity<OverviewPanel>,
    primary_chat: Entity<ChatPane>,
    secondary_chat: Entity<ChatPane>,
    right_pane: Entity<AgentRightPane>,
    pub(super) dragging: Option<SplitterKind>,
    pub(super) drag_sidebar_width: Option<f32>,
    pub(super) drag_right_pane_width: Option<f32>,
    pub(super) drag_overview_percent: Option<f32>,
    pub(super) drag_split_percent: Option<u8>,
    was_agent_mode: bool,
    sidebar_hidden: bool,
    _subscriptions: Vec<Subscription>,
}

impl AgentView {
    pub fn new(
        state: Entity<WorkbenchState>,
        terminal_dock: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sidebar = cx.new(|cx| ThreadSidebar::new(state.clone(), cx));
        let overview = cx.new(|cx| OverviewPanel::new(state.clone(), cx));
        let primary_chat = cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Primary, window, cx));
        let secondary_chat =
            cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Secondary, window, cx));
        let right_pane = cx.new(|cx| AgentRightPane::new(state.clone(), terminal_dock, window, cx));
        let was_agent_mode = state.read(cx).window_mode == WorkbenchWindowMode::Agent;

        let sidebar_hidden = state.read(cx).sidebar_collapsed;

        let sub = cx.observe_in(&state, window, |this, state, window, cx| {
            let snap = state.read(cx);
            let in_agent = snap.window_mode == WorkbenchWindowMode::Agent;
            let hidden = snap.sidebar_collapsed;
            if hidden && !std::mem::replace(&mut this.sidebar_hidden, hidden) {
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.give_up_focus(window, cx));
                this.overview
                    .update(cx, |overview, cx| overview.give_up_focus(window, cx));
            }
            this.sidebar_hidden = hidden;
            if in_agent {
                this.was_agent_mode = true;
                cx.notify();
            } else if this.was_agent_mode {
                this.was_agent_mode = false;
            }
        });
        let bounds_sub = cx.observe_window_bounds(window, |_, _, cx| cx.notify());
        Self {
            state,
            sidebar,
            overview,
            primary_chat,
            secondary_chat,
            right_pane,
            dragging: None,
            drag_sidebar_width: None,
            drag_right_pane_width: None,
            drag_overview_percent: None,
            drag_split_percent: None,
            was_agent_mode,
            sidebar_hidden,
            _subscriptions: vec![sub, bounds_sub],
        }
    }
}

impl Render for AgentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dragging.is_some() && !cx.has_active_drag() {
            self.finish_drag(cx);
        }
        let viewport_w = f32::from(window.viewport_size().width);
        let (palette, collapsed, split_pct, active_in_secondary, sidebar_w, layout_plan) = {
            let s = self.state.read(cx);
            let in_sec = s.split_chats.as_ref().is_some_and(|sp| {
                s.active_chat_id.as_deref() == Some(sp.secondary_chat_id.as_str())
            });
            let pct = s
                .split_chats
                .as_ref()
                .map(|sp| sp.split_percent)
                .unwrap_or(DEFAULT_SPLIT_PERCENT);
            let (sidebar_w, layout_plan) = s.resolve_agent_layout_with_overrides(
                viewport_w,
                self.drag_sidebar_width,
                self.drag_right_pane_width,
            );
            (
                s.palette(),
                s.sidebar_collapsed,
                self.drag_split_percent.unwrap_or(pct),
                in_sec,
                sidebar_w,
                layout_plan,
            )
        };
        let has_split = layout_plan.show_split;
        let right_mode = layout_plan.right_mode;
        let right_expanded = matches!(right_mode, AgentRightPaneMode::Expanded);
        let joined_right = matches!(right_mode, AgentRightPaneMode::Inline { .. });

        let chat_card = |chat: &Entity<ChatPane>| {
            div()
                .h_full()
                .min_w_0()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .overflow_hidden()
                .child(cached_unless_screen_reader(
                    chat.clone(),
                    StyleRefinement::default().size_full(),
                    window,
                ))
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
            .when(!collapsed, |root| {
                root.child(self.render_sidebar(sidebar_w, palette, window, cx))
            });

        let toggle_side_st = self.state.clone();
        root = root.child(render_vertical_splitter_with_click(
            "splitter-agent-sidebar",
            SplitterKind::AgentSidebar,
            !collapsed && viewport_w >= 960.0 && self.dragging == Some(SplitterKind::AgentSidebar),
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

        if !right_expanded {
            if has_split {
                let primary_grow = f32::from(split_pct);
                let secondary_grow = f32::from(100u8.saturating_sub(split_pct).max(1));
                root = root
                    .child(
                        chat_card(&self.primary_chat)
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
                        chat_card(&self.secondary_chat)
                            .flex_grow(secondary_grow)
                            .flex_basis(px(0.0)),
                    );
            } else {
                // S-111: keep each split pane bound to its own chat so collapsing/restoring a split
                // never swaps `last_chat_id` or wipes expanded turns, scroll, Find, or approval text.
                let active_pane = if active_in_secondary {
                    &self.secondary_chat
                } else {
                    &self.primary_chat
                };
                root = root.child(chat_card(active_pane).flex_1());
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

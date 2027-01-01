//! Agent Mode GPUI seam: thread sidebar, bounded 1-2 split chat panes, composer, and right pane.

mod chat_actions;
mod chat_brand;
pub(crate) mod chat_pane;
mod composer;
mod composer_access;
mod drag;
mod error_banner;
pub(crate) mod right_pane;
mod sidebar;
mod thread_sidebar;
mod widgets;

use gpui::{
    Context, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement,
    Render, Styled, Subscription, Window, div, hsla, prelude::*, px,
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
use crate::ui::picks;

pub(crate) use self::chat_actions::{
    archive_chat_with_undo, archived_place, confirm_delete_label, create_chat_in_project,
    delete_archived_chat_confirmed, deleted_message, format_relative_age, mark_chat_unread_action,
    open_chat_to_side_in_project, remove_project_with_cleanup, restore_archived_chat,
    toggle_pin_chat,
};
pub(crate) use self::chat_brand::{
    binding_brand, binding_mark, chat_brands, harness_of_binding, resolve_chat_brand,
};
pub use self::chat_pane::{
    ApprovalOptionSpec, CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX,
    CODE_BLOCK_HORIZONTAL_PADDING_PX, CodeBlockCornerColors, EarlierPageEntry, EarlierTurnsState,
    FollowBottomState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES,
    MAX_INLINE_SUBAGENT_CRUMBS, MAX_UNLOADED_NEWER_CURSORS, PageLoad, ProjectedChildTranscript,
    RenderedFindRegistry, SUBAGENT_PAGE_TURNS, UserBubbleSegment,
    age_clock::AgeClock,
    annotations, artifact_card, build_approval_options, build_user_input_answers,
    chat_text_view_style, code_block_corner_colors, compute_breadcrumb_crumbs,
    display_prefs as transcript_display_prefs, error_format,
    find_cache::{
        FindMatch, MAX_FIND_PARSE_BYTES, MAX_FIND_PARSE_CACHE, UnmountedFindParseCache, UnreadItem,
        find_parse_memory_stat,
    },
    format as transcript_format, format_resolved_approval_summary, image_budget, md_links,
    parse_user_bubble_segments,
    prep_cache::{PrepCounters, PreparedTranscriptSummary, RemovedByRewind, TranscriptPrepCache},
    project_child_transcript_chunks, selectable_md,
    shimmer::ShimmerClock,
    should_reattach_live_for_activity,
    turn_actions::{TurnActionInput, TurnMessageActions, resolve_turn_message_actions},
    turn_window::{
        MAX_OFFSCREEN_MARKDOWN_BYTES, MAX_OFFSCREEN_MARKDOWN_TURNS, markdown_offscreen_bytes,
        markdown_offscreen_memory_stat,
    },
};
pub(crate) use self::chat_pane::{ChatPane, message_marks::GoToMessage};
pub(crate) use self::chat_pane::{STARTER_PROMPTS, Summary, SummaryBox, render_question_url_row};
pub(crate) use self::chat_pane::{choice_replaces_text, text_replaces_choice, texts_to_send};
pub(crate) use self::composer::ComposerView;
pub(crate) use self::composer::context_popover::{chat_context_usage, render_context_ring};
pub use self::composer::dispatch::resolve_composer_slash_commands;
pub(crate) use self::composer::model_menu_parts::cap_effort;
pub use self::composer::outdated_banner::{OutdatedHarnessPrompt, outdated_harness_prompt_for};
pub use self::composer::{
    FooterLayoutSpec, composer_bar_harnesses, ranked_slash_entries, resolve_footer_layout,
    split_voice_display_segments, voice_active_word_color,
};
use self::error_banner::{TurnErrorBannerProps, render_turn_error_banner};
pub use self::right_pane::AgentRightPane;
pub mod artifact_surface {
    pub use super::right_pane::artifact_catalog::*;
    pub use super::right_pane::artifact_catalog_cache::{
        ArtifactCatalogKey, OlderArtifactScanArgs, SharedArtifactCatalog,
        scan_older_page_artifacts_streaming,
    };
    pub use super::right_pane::artifact_drag::ArtifactDragPayload;
    pub(crate) use super::right_pane::artifact_drag::new_artifact_drag_ghost;
    pub use super::right_pane::artifact_model::*;
    pub use super::right_pane::artifact_sync::extract_older_turn_artifacts;
    pub(crate) use super::right_pane::artifact_sync::load_db_artifact_summaries;
    pub(crate) use super::right_pane::artifact_writing::show_unsaved;
    pub(crate) use super::right_pane::workspace_preview_cache::workspace_media_manifest_json;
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
    sidebar_hidden: bool,
    _subscriptions: Vec<Subscription>,
}

impl AgentView {
    pub(crate) const fn right_pane(&self) -> &Entity<AgentRightPane> {
        &self.right_pane
    }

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
        let sidebar_hidden = state.read(cx).sidebar_collapsed;

        let sub = cx.observe_in(&state, window, |this, state, window, cx| {
            let snap = state.read(cx);
            let in_agent = snap.window_mode == WorkbenchWindowMode::Agent;
            let hidden = snap.sidebar_collapsed;
            if hidden && !this.sidebar_hidden {
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.give_up_focus(window, cx));
                this.overview
                    .update(cx, |overview, cx| overview.give_up_focus(window, cx));
            }
            this.sidebar_hidden = hidden;
            if in_agent {
                cx.notify();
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
        let s = self.state.read(cx);
        let (palette, collapsed) = (s.palette(), s.sidebar_collapsed);
        let split = s.split_chats.as_ref();
        let split_pct = split.map_or(DEFAULT_SPLIT_PERCENT, |split| split.split_percent);
        let split_pct = self.drag_split_percent.unwrap_or(split_pct);
        let (sidebar_w, layout_plan) = s.resolve_agent_layout_with_overrides(
            viewport_w,
            self.drag_sidebar_width,
            self.drag_right_pane_width,
        );
        let has_split = layout_plan.show_split;
        let right_mode = layout_plan.right_mode;
        let right_expanded = matches!(right_mode, AgentRightPaneMode::Expanded);
        let joined_right = matches!(right_mode, AgentRightPaneMode::Inline { .. });

        let card = || {
            div()
                .rounded(px(10.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .overflow_hidden()
        };
        let chat_card = |chat: &Entity<ChatPane>| {
            let chat = ChatPane::render_cached(chat, window, cx);
            card().h_full().min_w_0().child(chat)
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

        root = root.child(render_vertical_splitter_with_click(
            "splitter-agent-sidebar",
            SplitterKind::AgentSidebar,
            !collapsed && viewport_w >= 960.0 && self.dragging == Some(SplitterKind::AgentSidebar),
            palette,
            Some(picks(&self.state, |s, _, cx| {
                s.sidebar_collapsed = !s.sidebar_collapsed;
                cx.notify();
            })),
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
                root = root.child(chat_card(self.active_pane(cx)).flex_1());
            }
        }

        if joined_right {
            root = root.child(render_vertical_splitter_with_click(
                "splitter-agent-right-pane",
                SplitterKind::AgentRightPane,
                self.dragging == Some(SplitterKind::AgentRightPane),
                palette,
                Some(picks(&self.state, |s, _, cx| {
                    s.set_right_pane(false, false, cx);
                })),
            ));
        }

        let right_card = || card().child(self.right_pane.clone());
        root = root.children(match right_mode {
            AgentRightPaneMode::Expanded => Some(right_card().h_full().flex_1().min_w_0()),
            AgentRightPaneMode::Inline { width } => {
                Some(right_card().h_full().w(px(width)).flex_shrink_0())
            }
            _ => None,
        });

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
                        right_card()
                            .id("agent-right-drawer")
                            .absolute()
                            .top_0()
                            .bottom(px(8.0))
                            .right(px(8.0))
                            .w(px(width))
                            .border_color(palette.hairline_strong)
                            .shadow_lg()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    ),
            );
        }

        root
    }
}

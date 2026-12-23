//! Agent Mode chat pane (`sage-ui-refresh` `C01`, `C09–C14`): entity, Find cache, render root.

pub mod annotations;
pub(crate) mod approval;
mod approval_card;
mod approval_keys;
mod approval_ui;
pub mod artifact_card;
mod cards;
pub mod display_prefs;
mod draft;
mod earlier_turns;
mod earlier_turns_ui;
pub mod error_format;
mod error_match;
mod file_edits;
mod find_cache;
mod find_registry;
mod finished_work;
pub mod format;
mod header;
mod header_breadcrumb;
mod image_cache;
mod images_strip;
mod items;
mod load_state;
pub mod md_links;
mod md_preprocess;
mod md_style;
mod md_view;
mod message_as_answer;
mod pane_ops;
mod pending_turn;
mod pinned_request;
mod plan_card;
mod proposed_plan;
mod question_card;
mod request_answers;
mod request_frame;
mod resize_anchor;
mod resize_reveal;
mod resize_target;
mod retry_folding;
mod return_banner;
mod rollup;
mod scroll_owner;
pub mod selectable_md;
mod selection_overlay;
mod selection_scope;
mod shell_card;
mod shimmer;
mod subagent_center;
mod subagent_group;
mod subagent_project;
mod subagent_row;
mod subagent_view;
mod summary_box;
mod thread_links;
mod tool_detail;
mod tool_extra;
mod tool_groups;
mod tool_net_rows;
mod tool_rows;
mod tool_wording;
mod turn;
pub(super) mod turn_actions;
mod turn_items;
mod user_bubble;
mod user_bubble_body;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Image, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, prelude::*,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_flex;

use sage_domain::chat::WorkbenchWindowMode;

pub use self::approval::{ApprovalOptionSpec, build_approval_options};
pub use self::approval_ui::format_resolved_approval_summary;
pub(crate) use self::approval_ui::render_question_url_row;
pub(crate) use self::draft::STARTER_PROMPTS;
use self::draft::{
    ChatPaneRenderSnapshot, SnapshotCaptureArgs, compute_chat_pane_width, make_overflow_toggle,
};
pub use self::earlier_turns::{
    EarlierPageEntry, EarlierTurnsState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES,
    MAX_UNLOADED_NEWER_CURSORS, PendingScrollRestore, compute_scroll_offset_after_top_change,
    should_reattach_live_for_activity,
};
use self::find_cache::register_chat_find_invalidator;
pub use self::find_cache::{
    MAX_FIND_PARSE_CACHE, UnmountedFindParseCache, count_loaded_turns_find_matches,
};
pub use self::find_registry::RenderedFindRegistry;
pub use self::header::FollowBottomState;
use self::header::{FindMatch, render_find_bar, slot_owns_chat_controls, sync_find_bar_visibility};
pub use self::header_breadcrumb::{MAX_INLINE_SUBAGENT_CRUMBS, compute_breadcrumb_crumbs};
pub(crate) use self::image_cache::{decode_data_url_image, decode_workspace_image};
pub use self::md_style::{
    CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX, CODE_BLOCK_HORIZONTAL_PADDING_PX,
    CodeBlockCornerColors, chat_text_view_style, code_block_corner_colors,
};
use self::pending_turn::{handle_pane_focus_click, layout_with_overview};
pub use self::question_card::build_user_input_answers;
use self::return_banner::{
    LoadedChatBodyProps, RenderLifecycleSync, render_loaded_chat_body, render_return_thread_banner,
    sync_render_lifecycle,
};
use self::shimmer::shimmer_phase_now;
pub use self::subagent_project::{
    ProjectedChildTranscript, SUBAGENT_PAGE_TURNS, project_child_transcript_chunks,
};
pub(crate) use self::subagent_row::render_subagent_status_chip;
use self::subagent_view::{render_right_pane_subagent, render_subagent_transcript_view};
pub(crate) use self::summary_box::{Summary, SummaryBox};
pub use self::tool_rows::{effective_shell_command_and_input, effective_shell_label};
pub use self::user_bubble_body::{
    UserBubbleSegment, count_user_bubble_find_matches, parse_user_bubble_segments,
};
use super::composer::ComposerView;
use super::composer::attachment_names::AttachmentNameCache;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::state::WorkbenchState;

type FindCacheKey = (Option<String>, u64, u64, u64, String);

pub(crate) struct ChatPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) slot: ChatSlot,
    pub(super) composer: Entity<ComposerView>,
    pub(super) scroll_handle: ScrollHandle,
    pub(super) find_input: Entity<InputState>,
    pub(super) find_debounced_query: String,
    pub(super) find_debounce_task: Option<Task<()>>,
    find_match_idx: usize,
    pub(super) find_has_jumped: bool,
    pub(super) find_pending_enter_jump: bool,
    pub(super) find_jump_nonce: u64,
    pub(super) find_temp_expanded_turn: Option<String>,
    find_cache_key: Option<FindCacheKey>,
    find_matches: Vec<FindMatch>,
    find_match_items: HashSet<usize>,
    find_parse_cache: UnmountedFindParseCache,
    rendered_find_rev: u64,
    pub(super) was_find_open: bool,
    pub(super) approval_focus: FocusHandle,
    pub(super) approval_input: Entity<InputState>,
    pub(super) selected_approval_idx: usize,
    pub(super) picked_answer: Option<Task<()>>,
    pub(super) approval_summary: SummaryBox,
    pub(super) question_choices: HashMap<String, Vec<String>>,
    pub(super) question_inputs: HashMap<String, Entity<InputState>>,
    pub(super) question_input_subs: Vec<Subscription>,
    last_approval_request_id: Option<String>,
    approval_shown_at: std::time::Instant,
    last_chat_id: Option<String>,
    pub(super) follow_bottom: FollowBottomState,
    pub(super) thought_overrides: HashMap<String, bool>,
    pub(super) expanded_prompts: HashSet<String>,
    pub(super) shell_overrides: HashMap<String, bool>,
    pub(super) diff_overrides: HashMap<String, bool>,
    pub(super) tool_group_overrides: HashMap<String, bool>,
    pub(super) expanded_turns: HashSet<String>,
    pub(super) collapsed_image_strips: HashSet<String>,
    pub(super) image_cache: HashMap<String, Option<Arc<Image>>>,
    pub(super) image_cache_order: VecDeque<String>,
    attachment_name_cache: AttachmentNameCache,
    earlier_turns: earlier_turns::EarlierTurnsState,
    last_live_turn_id: Option<String>,
    had_pending_send: bool,
    scroll_turn_offset: usize,
    resize_anchor: resize_anchor::ResizeScrollTracker,
    pub(super) shimmer_task: Option<Task<()>>,
    pub(super) pending_shimmer_task: Option<Task<()>>,
    pub(super) chat_load_delay: crate::loading::DelayedLoadTracker,
    pub(super) crumb_overflow_open: bool,
    pub(super) overview_docked_right: bool,
    pub(super) rewind_menu_turn_id: Option<String>,
    pub(super) pending_jump_anchor: Option<(String, crate::mermaid::JumpAnchorSlot)>,
    subagent_ctx: subagent_row::SubagentRenderCtx,
    pub(super) artifact_card_cache: artifact_card::ArtifactCardCatalogCache,
    selection: selection_overlay::ChatSelectionState,
    _subscriptions: Vec<Subscription>,
}

impl ChatPane {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.weak_entity();
        let composer = cx.new(|cx| ComposerView::new(state.clone(), slot, pane, window, cx));
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in chat…"));
        let approval_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Or tell the agent what to do instead…")
        });
        selection_overlay::wire_composer_citation_edit(&composer, cx);
        draft::register_chat_selection_listener(slot.tag(), cx);
        register_chat_find_invalidator(slot.tag(), cx);

        let state_sub = cx.observe_in(&state, window, |this, st, win, cx| {
            let snap = st.read(cx);
            if snap.window_mode != WorkbenchWindowMode::Agent {
                this.shimmer_task = None;
                this.pending_shimmer_task = None;
                return;
            }
            let cid = resolve_slot_chat_id(snap, this.slot);
            let open =
                snap.chat_find_open && slot_owns_chat_controls(snap, this.slot, cid.as_deref());
            sync_find_bar_visibility(this, open, win, cx);
            cx.notify();
        });
        let find_sub = cx.subscribe(&find_input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.schedule_find_query_change(cx),
            InputEvent::PressEnter { .. } => this.submit_find_enter(cx),
            _ => {}
        });
        let approval_sub = cx.subscribe_in(
            &approval_input,
            window,
            |this, _, ev: &InputEvent, w, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.submit_pending_approval_alternative(w, cx),
                _ => {}
            },
        );

        Self {
            state,
            slot,
            composer,
            scroll_handle: ScrollHandle::new(),
            find_input,
            find_debounced_query: String::new(),
            find_debounce_task: None,
            find_match_idx: 0,
            find_has_jumped: false,
            find_pending_enter_jump: false,
            find_jump_nonce: 0,
            find_temp_expanded_turn: None,
            find_cache_key: None,
            find_matches: Vec::new(),
            find_match_items: HashSet::new(),
            find_parse_cache: UnmountedFindParseCache::default(),
            rendered_find_rev: 0,
            was_find_open: false,
            approval_focus: cx.focus_handle(),
            approval_input,
            selected_approval_idx: 0,
            picked_answer: None,
            approval_summary: SummaryBox::default(),
            question_choices: HashMap::new(),
            question_inputs: HashMap::new(),
            question_input_subs: Vec::new(),
            last_approval_request_id: None,
            approval_shown_at: cx.background_executor().now(),
            last_chat_id: None,
            follow_bottom: FollowBottomState::new(),
            thought_overrides: HashMap::new(),
            expanded_prompts: HashSet::new(),
            shell_overrides: HashMap::new(),
            diff_overrides: HashMap::new(),
            tool_group_overrides: HashMap::new(),
            expanded_turns: HashSet::new(),
            collapsed_image_strips: HashSet::new(),
            image_cache: HashMap::new(),
            image_cache_order: VecDeque::new(),
            attachment_name_cache: AttachmentNameCache::default(),
            earlier_turns: earlier_turns::EarlierTurnsState::default(),
            last_live_turn_id: None,
            had_pending_send: false,
            scroll_turn_offset: 0,
            resize_anchor: resize_anchor::ResizeScrollTracker::default(),
            shimmer_task: None,
            pending_shimmer_task: None,
            chat_load_delay: crate::loading::DelayedLoadTracker::default(),
            crumb_overflow_open: false,
            overview_docked_right: false,
            rewind_menu_turn_id: None,
            pending_jump_anchor: None,
            subagent_ctx: subagent_row::SubagentRenderCtx::default(),
            artifact_card_cache: Default::default(),
            selection: selection_overlay::ChatSelectionState::new(cx),
            _subscriptions: vec![state_sub, find_sub, approval_sub],
        }
    }
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = cx.entity();
        if self.slot == ChatSlot::RightSubagent {
            return render_right_pane_subagent(self, &pane, window, cx);
        }
        let (slot_tag, find_query) = (self.slot.tag(), self.find_debounced_query.clone());
        let vp = window.viewport_size().map(f32::from);
        let (chat_id, revision, is_split, pane_w, show_find, owns_overview) = {
            let s = self.state.read(cx);
            let cid = resolve_slot_chat_id(s, self.slot);
            let (split, pw) = compute_chat_pane_width(s, vp.width);
            let owns = slot_owns_chat_controls(s, self.slot, cid.as_deref());
            let find_open = s.chat_find_open && owns;
            (cid, s.projection_revision, split, pw, find_open, owns)
        };
        sync_render_lifecycle(
            self,
            &RenderLifecycleSync {
                chat_id: chat_id.as_deref(),
                slot_tag,
                revision,
                show_find,
                find_query: &find_query,
            },
            &pane,
            window,
            cx,
        );
        let active_find = self.find_matches.get(self.find_match_idx).copied();
        let active_find_query =
            (show_find && !find_query.is_empty()).then_some(find_query.as_str());

        let (has_live_turn, has_pending_send, has_messages) =
            pending_turn::pane_activity_flags(self.state.read(cx), chat_id.as_deref());
        self.sync_shimmer_timer(has_live_turn, cx);
        pending_turn::sync_pending_shimmer_timer(self, has_pending_send, cx);
        let shimmer_phase = ((has_live_turn || has_pending_send) && !cx.reduce_motion())
            .then(shimmer_phase_now)
            .unwrap_or(0.0);
        let effective_pane_w = self.resize_anchor.measured_width_px().unwrap_or(pane_w);
        let overview = pending_turn::resolve_overview_dock(self, owns_overview, pane_w, cx);
        let snap = ChatPaneRenderSnapshot::capture(
            &self.state,
            SnapshotCaptureArgs {
                slot: self.slot,
                slot_tag,
                chat_id: chat_id.as_deref(),
                is_split,
                narrow: effective_pane_w <= 460.0,
                overflow_open: self.crumb_overflow_open,
                on_toggle_overflow: make_overflow_toggle(pane.clone()),
            },
            cx,
        );
        if snap.sub_stack_len <= MAX_INLINE_SUBAGENT_CRUMBS && self.crumb_overflow_open {
            self.crumb_overflow_open = false;
        }
        let palette = snap.palette;
        let body: AnyElement = if let Some(sub) = snap.active_sub {
            self.chat_load_delay.reset();
            render_subagent_transcript_view(self, &sub, &pane, &palette, window, cx)
        } else if has_messages || has_pending_send {
            self.chat_load_delay.reset();
            let props = LoadedChatBodyProps {
                chat_id: chat_id.as_deref(),
                harness_brand: snap.harness_brand,
                active_pid: snap.active_pid.as_deref(),
                active_find,
                find_query: active_find_query,
                shimmer_phase,
            };
            render_loaded_chat_body(self, &props, &palette, &pane, window, cx)
        } else {
            load_state::render_unloaded_chat_body(
                self,
                chat_id.as_deref(),
                snap.active_pid.as_deref(),
                &snap.draft,
                palette,
                cx,
            )
        };
        let (st, cid, comp) = (self.state.clone(), chat_id.clone(), self.composer.clone());
        v_flex()
            .id(SharedString::from(format!("chat-pane-{slot_tag}")))
            .debug_selector(move || format!("chat-pane-{slot_tag}"))
            .size_full()
            .on_action(cx.listener(|t, _: &crate::shell::DismissOverlay, _, cx| {
                t.dismiss_rewind_menu_overlay(cx);
            }))
            .on_click(move |_, w, cx| {
                handle_pane_focus_click(&st, cid.as_deref(), slot_tag, &comp, w, cx);
            })
            .child(snap.hdr)
            .when_some(snap.return_pill, |this, o| {
                this.child(render_return_thread_banner(o.title, &self.state, &palette))
            })
            .when(show_find, |this| {
                this.child(render_find_bar(
                    &self.state,
                    &self.find_input,
                    self.find_match_idx,
                    self.find_matches.len(),
                    self.has_unloaded_history(cx),
                    &palette,
                    &pane,
                ))
            })
            .child(layout_with_overview(
                self,
                &pane,
                body,
                (overview, vp.height),
                palette,
                cx,
            ))
            .into_any_element()
    }
}

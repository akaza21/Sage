//! Agent Mode chat pane (`sage-ui-refresh` `C01`, `C09–C14`): entity, Find cache, render root.

pub mod annotations;
mod approval;
mod approval_card;
mod approval_ui;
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
pub mod format;
mod header;
mod image_cache;
mod images_strip;
mod items;
pub mod md_links;
mod md_preprocess;
mod md_style;
mod md_view;
mod pane_ops;
mod pending_turn;
mod question_card;
mod resize_anchor;
mod resize_reveal;
mod return_banner;
mod rollup;
pub mod selectable_md;
mod selection_overlay;
mod selection_scope;
mod shell_card;
mod shimmer;
mod subagent_view;
mod tool_detail;
mod tool_extra;
mod tool_groups;
mod tool_net_rows;
mod tool_rows;
mod turn;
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
use self::draft::{ChatPaneRenderSnapshot, render_draft_view};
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
pub(crate) use self::image_cache::{decode_data_url_image, decode_workspace_image};
pub use self::md_style::{
    CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX, CODE_BLOCK_HORIZONTAL_PADDING_PX,
    CodeBlockCornerColors, chat_text_view_style, code_block_corner_colors,
};
pub use self::question_card::build_user_input_answers;
use self::return_banner::{
    LoadedChatBodyProps, chat_has_live_work, render_chat_overview_overlay, render_loaded_chat_body,
    render_return_thread_banner,
};
use self::shimmer::shimmer_phase_now;
use self::subagent_view::render_subagent_transcript_view;
pub(crate) use self::tool_extra::resolve_subagent_child_binding;
pub use self::tool_rows::{effective_shell_command_and_input, effective_shell_label};
pub use self::user_bubble_body::{
    UserBubbleSegment, count_user_bubble_find_matches, parse_user_bubble_segments,
};
use super::composer::ComposerView;
use super::composer::attachment_names::AttachmentNameCache;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::state::WorkbenchState;

type FindCacheKey = (Option<String>, u64, u64, u64, String);

pub(super) struct ChatPane {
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
    pub(super) find_saved_scroll: Option<(gpui::Point<gpui::Pixels>, bool)>,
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
    pub(super) question_choices: HashMap<String, Vec<String>>,
    pub(super) question_inputs: HashMap<String, Entity<InputState>>,
    pub(super) question_input_subs: Vec<Subscription>,
    last_approval_request_id: Option<String>,
    last_chat_id: Option<String>,
    pub(super) follow_bottom: FollowBottomState,
    pub(super) thought_overrides: HashMap<String, bool>,
    pub(super) expanded_prompts: HashSet<String>,
    pub(super) shell_overrides: HashMap<String, bool>,
    pub(super) expanded_diffs: HashSet<String>,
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
        let composer = cx.new(|cx| ComposerView::new(state.clone(), slot, window, cx));
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in chat…"));
        let approval_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Or tell the agent what to do instead…")
        });
        let approval_focus = cx.focus_handle();
        let (selection, selection_edit_sub) =
            selection_overlay::ChatSelectionState::new(window, cx);
        selection_overlay::register_chat_selection_listener(slot.tag(), cx);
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
            |this, _, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_pending_approval_alternative(w, cx);
                }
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
            find_saved_scroll: None,
            find_temp_expanded_turn: None,
            find_cache_key: None,
            find_matches: Vec::new(),
            find_match_items: HashSet::new(),
            find_parse_cache: UnmountedFindParseCache::default(),
            rendered_find_rev: 0,
            was_find_open: false,
            approval_focus,
            approval_input,
            selected_approval_idx: 0,
            question_choices: HashMap::new(),
            question_inputs: HashMap::new(),
            question_input_subs: Vec::new(),
            last_approval_request_id: None,
            last_chat_id: None,
            follow_bottom: FollowBottomState::new(),
            thought_overrides: HashMap::new(),
            expanded_prompts: HashSet::new(),
            shell_overrides: HashMap::new(),
            expanded_diffs: HashSet::new(),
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
            selection,
            _subscriptions: vec![state_sub, find_sub, approval_sub, selection_edit_sub],
        }
    }
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = cx.entity();
        let slot_tag = self.slot.tag();
        let find_query = self.find_debounced_query.clone();

        let viewport_w = f32::from(window.viewport_size().width);
        let viewport_h = f32::from(window.viewport_size().height);
        let (chat_id, revision, is_split, show_find) = {
            let s = self.state.read(cx);
            let cid = resolve_slot_chat_id(s, self.slot);
            let split = s.resolve_agent_layout_for_viewport(viewport_w).show_split;
            let find = s.chat_find_open && slot_owns_chat_controls(s, self.slot, cid.as_deref());
            (cid, s.projection_revision, split, find)
        };
        if self.last_chat_id != chat_id {
            self.last_chat_id = chat_id.clone();
            self.clear_transient_state(cx);
            self.approval_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
        }
        self.earlier_turns
            .flush_scroll_restore(&self.scroll_handle, &pane, window);
        self.resize_anchor.sync_on_render(
            &self.scroll_handle,
            slot_tag,
            self.follow_bottom.is_following(),
            &pane,
            window,
            cx,
        );
        self.sync_pending_approval_state(chat_id.as_deref(), window, cx);
        if show_find {
            self.sync_find_cache(chat_id.as_deref(), revision, &find_query, cx);
            self.flush_pending_find_enter_jump(cx);
        } else {
            self.find_matches.clear();
            self.find_match_items.clear();
            self.find_cache_key = None;
            self.find_parse_cache.clear();
        }
        let active_find = self.find_matches.get(self.find_match_idx).copied();
        let active_find_query =
            (show_find && !find_query.is_empty()).then_some(find_query.as_str());

        let (has_live_turn, has_pending_send, has_loaded_turns) = {
            let s = self.state.read(cx);
            let in_agent = s.window_mode == WorkbenchWindowMode::Agent;
            let chat_key = chat_id.as_deref().unwrap_or(crate::state::DRAFT_CHAT_KEY);
            let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
            let pending = s.pending_send_turns.contains_key(chat_key);
            (
                in_agent && loaded.is_some_and(chat_has_live_work),
                in_agent && pending,
                loaded.is_some_and(|l| !l.view.turns.is_empty()),
            )
        };
        self.sync_shimmer_timer(has_live_turn, cx);
        pending_turn::sync_pending_shimmer_timer(self, has_pending_send, cx);
        let shimmer_phase = if has_live_turn || has_pending_send {
            shimmer_phase_now()
        } else {
            0.0
        };
        let snap = {
            let s = self.state.read(cx);
            let owns = slot_owns_chat_controls(s, self.slot, chat_id.as_deref());
            ChatPaneRenderSnapshot::capture(
                &self.state,
                s,
                self.slot,
                slot_tag,
                chat_id.as_deref(),
                is_split,
                owns,
            )
        };
        let palette = snap.palette;
        let body: AnyElement = if let Some(sub) = snap.active_sub {
            render_subagent_transcript_view(&sub, &snap.parent_title, &self.state, &palette)
        } else if has_loaded_turns || has_pending_send {
            let props = LoadedChatBodyProps {
                chat_id: chat_id.as_deref(),
                harness_brand: snap.harness_brand,
                active_pid: snap.active_pid.as_deref(),
                active_find,
                find_query: active_find_query,
                shimmer_phase,
            };
            render_loaded_chat_body(self, &props, &palette, &pane, cx)
        } else {
            render_draft_view(&snap.draft, &self.state, &self.composer, &palette, cx)
        };
        let overview_el = snap
            .owns_overview
            .then(|| render_chat_overview_overlay(&self.state, slot_tag, viewport_h, palette, cx));
        let (focus_st, focus_cid, focus_comp) =
            (self.state.clone(), chat_id, self.composer.clone());
        v_flex()
            .id(SharedString::from(format!("chat-pane-{slot_tag}")))
            .debug_selector(move || format!("chat-pane-{slot_tag}"))
            .size_full()
            .on_click(move |_, window, cx| {
                if let Some(cid) = focus_cid.as_ref() {
                    focus_st.update(cx, |st, cx| st.focus_visible_chat(cid.clone(), cx));
                }
                let (stuck_in_other_composer, on_root_fallback) = {
                    let s = focus_st.read(cx);
                    let other = s
                        .focused_composer_handle
                        .as_ref()
                        .is_some_and(|(tag, fh)| *tag != slot_tag && fh.is_focused(window));
                    let root = s
                        .root_focus_handle
                        .as_ref()
                        .is_some_and(|fh| fh.is_focused(window));
                    (other, root)
                };
                if stuck_in_other_composer || on_root_fallback || window.focused(cx).is_none() {
                    let ta_fh = focus_comp.read(cx).textarea_focus_handle(cx);
                    window.focus(&ta_fh, cx);
                }
            })
            .child(snap.hdr)
            .when_some(snap.return_pill, |this, origin| {
                this.child(render_return_thread_banner(
                    origin.title,
                    &self.state,
                    &palette,
                ))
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
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .overflow_hidden()
                    .child(
                        self.resize_anchor
                            .render_width_probe(pane.clone(), self.scroll_handle.clone()),
                    )
                    .child(body)
                    .when_some(overview_el, |d, ov| d.child(ov)),
            )
    }
}

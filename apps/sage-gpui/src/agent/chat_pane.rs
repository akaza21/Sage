//! Agent Mode chat pane (`sage-ui-refresh` `C01`, `C09–C14`): entity, Find cache, render root.

pub mod annotations;
pub(crate) mod answer_parts;
mod answer_pictures;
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
mod far_part;
mod file_edits;
mod find;
mod find_cache;
pub(crate) mod find_registry;
mod finished_work;
mod folded_attempts;
mod folds;
pub mod format;
mod header;
mod header_breadcrumb;
pub mod image_budget;
pub(crate) mod image_cache;
mod image_decode;
mod images_strip;
mod items;
mod load_state;
pub mod md_links;
mod md_preprocess;
mod md_style;
mod md_view;
mod message_as_answer;
mod message_buttons;
pub(crate) mod message_marks;
mod pane_ops;
mod pending_turn;
mod picture_links;
mod pinned_request;
pub(crate) mod plan_card;
mod prep_cache;
mod proposed_plan;
mod question_card;
mod request_answers;
mod request_frame;
mod resize_anchor;
mod resize_reveal;
mod retry_folding;
mod return_banner;
mod rewind_menu;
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
pub(crate) mod text_drawing;
mod thought;
mod thread_links;
mod tool_detail;
mod tool_extra;
mod tool_families;
mod tool_groups;
mod tool_net_rows;
mod tool_rows;
mod tool_wording;
mod transcript;
mod turn;
pub(super) mod turn_actions;
mod turn_ctx;
mod turn_items;
pub(crate) mod turn_window;
mod user_bubble;
mod user_bubble_body;

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_flex;

pub use self::approval::{ApprovalOptionSpec, build_approval_options};
pub(crate) use self::approval::{choice_replaces_text, text_replaces_choice, texts_to_send};
pub use self::approval_ui::format_resolved_approval_summary;
pub(crate) use self::approval_ui::render_question_url_row;
pub(crate) use self::draft::STARTER_PROMPTS;
use self::draft::{ChatPaneRenderSnapshot, SnapshotCaptureArgs, make_overflow_toggle};
pub use self::earlier_turns::{
    EarlierPageEntry, EarlierTurnsState, LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES,
    MAX_UNLOADED_NEWER_CURSORS, PageLoad, should_reattach_live_for_activity,
};
use self::find_cache::register_chat_find_invalidator;
pub use self::find_registry::RenderedFindRegistry;
pub use self::header::FollowBottomState;
pub use self::header_breadcrumb::{MAX_INLINE_SUBAGENT_CRUMBS, compute_breadcrumb_crumbs};
pub(crate) use self::image_cache::{decode_data_url_image, decode_workspace_image};
pub use self::md_style::{
    CODE_BLOCK_BOTTOM_PADDING_PX, CODE_BLOCK_HEADER_CLEARANCE_PX, CODE_BLOCK_HORIZONTAL_PADDING_PX,
    CodeBlockCornerColors, chat_text_view_style, code_block_corner_colors,
};
use self::pending_turn::handle_pane_focus_click;
pub use self::question_card::build_user_input_answers;
use self::return_banner::{
    LoadedChatBodyProps, RenderLifecycleSync, render_loaded_chat_body, render_return_thread_banner,
    sync_render_lifecycle,
};
pub(crate) use self::scroll_owner::keep_text_in_place;
pub(in crate::agent) use self::selection_overlay::add_citation;
use self::shimmer::ShimmerClock;
pub use self::subagent_project::{
    ProjectedChildTranscript, SUBAGENT_PAGE_TURNS, project_child_transcript_chunks,
};
pub(crate) use self::subagent_row::subagent_tooltip;
use self::subagent_view::{render_right_pane_subagent, render_subagent_transcript_view};
pub(crate) use self::summary_box::{Summary, SummaryBox};
pub use self::user_bubble_body::{UserBubbleSegment, parse_user_bubble_segments};
use super::composer::ComposerView;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::state::WorkbenchState;

pub(crate) struct ChatPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) slot: ChatSlot,
    pub(crate) composer: Entity<ComposerView>,
    pub(super) scroll_handle: ScrollHandle,
    find: find::ChatFind,
    pub(super) approval_focus: FocusHandle,
    pub(super) approval_input: Entity<InputState>,
    answering: request_answers::Answering,
    pub(super) question_choices: HashMap<String, Vec<String>>,
    pub(super) question_inputs: HashMap<String, Entity<InputState>>,
    pub(super) question_input_subs: Vec<Subscription>,
    last_approval_request_id: Option<String>,
    approval_shown_at: std::time::Instant,
    last_chat_id: Option<String>,
    pub(super) follow_bottom: FollowBottomState,
    room_below: folds::RoomBelow,
    pub(super) thought_overrides: HashMap<String, bool>,
    pub(super) expanded_prompts: HashSet<String>,
    pub(super) shell_overrides: HashMap<String, bool>,
    pub(super) diff_overrides: HashMap<String, bool>,
    pub(super) tool_group_overrides: HashMap<String, bool>,
    pub(super) expanded_turns: HashSet<String>,
    pub(super) collapsed_image_strips: HashSet<String>,
    images: image_cache::ImageCache,
    earlier_turns: earlier_turns::EarlierTurnsState,
    prep_cache: prep_cache::TranscriptPrepCache,
    last_live_turn_id: Option<String>,
    had_pending_send: bool,
    turn_window: turn_window::TurnWindow,
    transcript: Entity<transcript::Transcript>,
    message_marks: Entity<message_marks::MessageMarks>,
    resize_anchor: resize_anchor::ResizeScrollTracker,
    shimmer_clock: Entity<ShimmerClock>,
    pub(super) chat_load_delay: crate::loading::DelayedLoadTracker,
    pub(super) crumb_overflow_open: bool,
    pub(super) rewind_menu_turn_id: Option<String>,
    subagent_ctx: subagent_row::SubagentRenderCtx,
    pub(super) artifact_card_cache: artifact_card::ArtifactCardCatalogCache,
    selection: selection_overlay::ChatSelectionState,
    _subscriptions: Vec<Subscription>,
}

impl ChatPane {
    pub(crate) fn new(
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (pane, weak_pane) = (cx.entity(), cx.weak_entity());
        let composer = cx.new(|cx| ComposerView::new(state.clone(), slot, weak_pane, window, cx));
        let approval_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Or tell the agent what to do instead…")
        });
        let shimmer_clock = cx.new(|_| ShimmerClock::new());
        selection_overlay::wire_composer_citation_edit(&composer, cx);
        draft::register_chat_selection_listener(slot.tag(), cx);
        register_chat_find_invalidator(slot.tag(), cx);

        let release_sub = cx.on_release(|this, cx| {
            let scope = this.scope();
            this.shimmer_clock
                .update(cx, |clock, cx| clock.sync(false, cx));
            this.turn_window.release_scope(scope, cx);
            image_budget::release_image_scope(scope, None, cx);
            scroll_owner::TranscriptScrollOwner::clear_scope(scope, cx);
            RenderedFindRegistry::release_scope(scope, cx);
        });
        let state_sub = cx.observe_in(&state, window, |this, st, win, cx| {
            let snap = st.read(cx);
            if !this.slot.is_on_screen(snap) {
                this.shimmer_clock
                    .update(cx, |clock, cx| clock.sync(false, cx));
                return;
            }
            this.sync_find_open(this.find_is_shown(cx), win, cx);
            cx.notify();
        });
        let focus_sub = cx.on_focus_lost(window, Self::keep_transcript_focus);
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
            message_marks: message_marks::MessageMarks::beside(&pane, &state, slot, cx),
            state,
            slot,
            composer,
            scroll_handle: ScrollHandle::new(),
            find: find::ChatFind::new(window, cx),
            approval_focus: cx.focus_handle(),
            approval_input,
            answering: Default::default(),
            question_choices: HashMap::new(),
            question_inputs: HashMap::new(),
            question_input_subs: Vec::new(),
            last_approval_request_id: None,
            approval_shown_at: cx.background_executor().now(),
            last_chat_id: None,
            follow_bottom: FollowBottomState::new(),
            room_below: Default::default(),
            thought_overrides: HashMap::new(),
            expanded_prompts: HashSet::new(),
            shell_overrides: HashMap::new(),
            diff_overrides: HashMap::new(),
            tool_group_overrides: HashMap::new(),
            expanded_turns: HashSet::new(),
            collapsed_image_strips: HashSet::new(),
            images: Default::default(),
            earlier_turns: earlier_turns::EarlierTurnsState::default(),
            prep_cache: prep_cache::TranscriptPrepCache::default(),
            last_live_turn_id: None,
            had_pending_send: false,
            turn_window: Default::default(),
            transcript: cx.new(|cx| transcript::Transcript::new(&pane, cx)),
            resize_anchor: resize_anchor::ResizeScrollTracker::default(),
            shimmer_clock,
            chat_load_delay: crate::loading::DelayedLoadTracker::default(),
            crumb_overflow_open: false,
            rewind_menu_turn_id: None,
            subagent_ctx: subagent_row::SubagentRenderCtx::default(),
            artifact_card_cache: Default::default(),
            selection: selection_overlay::ChatSelectionState::new(cx),
            _subscriptions: vec![release_sub, state_sub, approval_sub, focus_sub],
        }
    }
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = cx.entity();
        if self.slot == ChatSlot::RightSubagent {
            return render_right_pane_subagent(self, &pane, window, cx);
        }
        let slot_tag = self.slot.tag();
        let viewport_w = f32::from(window.viewport_size().width);
        let (chat_id, revision, is_split, pane_w, show_find) = {
            let s = self.state.read(cx);
            let cid = resolve_slot_chat_id(s, self.slot);
            let (split, pw) = pane_ops::slot_width(s, self.slot, viewport_w);
            let find = self.find_is_shown(cx);
            (cid, s.projection_revision, split, pw, find)
        };
        sync_render_lifecycle(
            self,
            &RenderLifecycleSync {
                chat_id: chat_id.as_deref(),
                revision,
                show_find,
            },
            window,
            cx,
        );
        let (has_live_turn, has_pending_send, has_messages) =
            pending_turn::pane_activity_flags(self.state.read(cx), self.slot, chat_id.as_deref());
        let shimmer_active = has_live_turn || has_pending_send;
        self.shimmer_clock
            .update(cx, |clock, cx| clock.sync(shimmer_active, cx));
        let snap = ChatPaneRenderSnapshot::capture(
            &self.state,
            SnapshotCaptureArgs {
                slot: self.slot,
                slot_tag,
                chat_id: chat_id.as_deref(),
                is_split,
                narrow: (self.resize_anchor.measured_width()).unwrap_or(px(pane_w)) <= px(460.0),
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
                chat_id: chat_id.clone(),
                harness_brand: snap.harness_brand,
                active_pid: snap.active_pid.clone(),
                active_find: self.find.current(),
                find_query: self.find.query().filter(|_| show_find),
                shimmer_clock: Some(self.shimmer_clock.clone()),
            };
            render_loaded_chat_body(self, props, &palette, &pane, window, cx)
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
            .on_action(
                cx.listener(|t, _: &crate::shell::DismissOverlay, window, cx| {
                    if !t.dismiss_selection(window, cx) {
                        t.dismiss_rewind_menu_overlay(cx);
                    }
                }),
            )
            .on_click(move |_, w, cx| {
                handle_pane_focus_click(&st, cid.as_deref(), slot_tag, &comp, w, cx);
            })
            .children(snap.hdr)
            .when_some(snap.return_pill, |this, o| {
                this.child(render_return_thread_banner(o.title, &self.state, &palette))
            })
            .children(show_find.then(|| self.render_find_bar(&palette, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .child(self.render_width_probe(cx))
                    .child(body),
            )
            .into_any_element()
    }
}

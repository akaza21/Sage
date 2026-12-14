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
mod file_edits;
mod find_registry;
pub mod format;
mod header;
mod images_strip;
mod items;
mod md_preprocess;
mod md_style;
mod pane_ops;
mod pending_turn;
mod question_card;
mod return_banner;
mod rollup;
pub mod selectable_md;
mod selection_overlay;
mod shell_card;
mod shimmer;
mod subagent_view;
mod tool_detail;
mod tool_extra;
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
use self::draft::{DraftViewProps, render_draft_view};
pub use self::earlier_turns::{
    EarlierPageEntry, EarlierTurnsState, MAX_EARLIER_WINDOW_PAGES, MAX_UNLOADED_NEWER_CURSORS,
};
pub use self::header::FollowBottomState;
use self::header::{FindMatch, render_find_bar, render_header};
pub(crate) use self::images_strip::{decode_data_url_image, decode_workspace_image};
pub use self::md_style::{
    CODE_BLOCK_RIGHT_CLEARANCE_PX, CODE_BLOCK_VERTICAL_PADDING_PX, CodeBlockCornerColors,
    chat_text_view_style, code_block_corner_colors,
};
use self::pane_ops::register_chat_find_invalidator;
pub use self::question_card::build_user_input_answers;
use self::return_banner::{
    LoadedChatBodyProps, chat_has_live_work, render_chat_overview_overlay, render_loaded_chat_body,
    render_return_thread_banner,
};
use self::shimmer::shimmer_phase_now;
use self::subagent_view::render_subagent_transcript_view;
pub(crate) use self::tool_extra::resolve_subagent_child_binding;
pub use self::user_bubble_body::{
    UserBubbleSegment, count_user_bubble_find_matches, parse_user_bubble_segments,
};
use super::composer::ComposerView;
use super::composer::attachment_names::AttachmentNameCache;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::state::{ActiveOverlay, WorkbenchState};

type FindCacheKey = (Option<String>, u64, u64, u64, String);

pub(super) struct ChatPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) slot: ChatSlot,
    pub(super) composer: Entity<ComposerView>,
    pub(super) scroll_handle: ScrollHandle,
    find_input: Entity<InputState>,
    find_match_idx: usize,
    find_cache_key: Option<FindCacheKey>,
    find_matches: Vec<FindMatch>,
    rendered_find_rev: u64,
    was_find_open: bool,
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
    earlier_turns: EarlierTurnsState,
    scroll_turn_offset: usize,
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
            let is_split =
                snap.split_chats.is_some() && f32::from(win.viewport_size().width) >= 1080.0;
            let cid = resolve_slot_chat_id(snap, this.slot);
            let owns = if is_split {
                cid.is_some() && snap.active_chat_id == cid
            } else {
                this.slot == ChatSlot::Primary
            };
            let open = snap.chat_find_open && owns;
            if open && !this.was_find_open {
                this.find_input.update(cx, |inp, cx| inp.focus(win, cx));
            }
            this.was_find_open = open;
            cx.notify();
        });
        let find_sub = cx.subscribe(&find_input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                this.find_match_idx = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.step_find_match(1, cx),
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
            find_match_idx: 0,
            find_cache_key: None,
            find_matches: Vec::new(),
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
            earlier_turns: EarlierTurnsState::default(),
            scroll_turn_offset: 0,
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
        let find_query = self.find_input.read(cx).value().trim().to_lowercase();

        let viewport = window.viewport_size();
        let (viewport_w, viewport_h) = (f32::from(viewport.width), f32::from(viewport.height));
        let slot = self.slot;
        let is_owner_for_slot = |s: &WorkbenchState, cid: &Option<String>, split: bool| {
            if split {
                cid.is_some() && s.active_chat_id == *cid
            } else {
                slot == ChatSlot::Primary
            }
        };
        let (chat_id, revision, is_split, show_find) = {
            let s = self.state.read(cx);
            let cid = resolve_slot_chat_id(s, self.slot);
            let split = s.split_chats.is_some() && viewport_w >= 1080.0;
            let find = s.chat_find_open && is_owner_for_slot(s, &cid, split);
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
        self.sync_pending_approval_state(chat_id.as_deref(), window, cx);
        if show_find {
            let state_handle = self.state.clone();
            let s = state_handle.read(cx);
            let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
            self.sync_find_cache(chat_id.as_deref(), revision, loaded, &find_query, cx);
        } else {
            self.find_matches.clear();
            self.find_cache_key = None;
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
        let (
            palette,
            owns_overview,
            active_sub,
            return_pill,
            parent_title,
            harness_brand,
            active_pid,
            hdr,
            draft_props,
        ) = {
            let s = self.state.read(cx);
            let palette = s.palette();
            let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
            let owns_overview = s.overlay == Some(ActiveOverlay::Overview)
                && is_owner_for_slot(s, &chat_id, is_split);
            let active_sub = s.active_subagent.as_ref().and_then(|sub| {
                (chat_id.as_deref() == Some(sub.parent_chat_id.as_str())).then(|| sub.clone())
            });
            let return_pill = s
                .return_thread
                .clone()
                .filter(|ret| chat_id.as_deref() == Some(ret.target_chat_id.as_str()));
            let parent_title = loaded
                .map(|l| l.page.title.as_str().to_owned())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Parent chat".to_owned());
            let chat_key = chat_id.as_deref().unwrap_or(crate::state::DRAFT_CHAT_KEY);
            let harness_brand = loaded
                .and_then(|l| l.page.sessions.as_slice().last())
                .and_then(|sess| {
                    let bid = sess.binding_id.as_str();
                    s.harnesses
                        .iter()
                        .find(|h| h.binding_id.as_deref() == Some(bid) || h.id == bid)
                        .and_then(|h| h.brand)
                })
                .or_else(|| s.harness_for_chat(chat_key).and_then(|h| h.brand));
            let active_pid = s.active_project.as_ref().map(|p| p.id.clone());
            let mut hdr_palette = palette;
            hdr_palette.card = gpui::transparent_black();
            let hdr = render_header(
                &self.state,
                self.slot,
                s,
                chat_id.as_deref(),
                loaded,
                is_split,
                &hdr_palette,
            );
            let project_label = (!s.is_active_project_private())
                .then(|| s.active_project.as_ref().map(|p| p.name.clone()))
                .flatten()
                .unwrap_or_else(|| "Choose project".into());
            let harness_label = s
                .harness_for_chat(chat_key)
                .map_or_else(|| "No harness".into(), |h| h.name.clone());
            let draft = DraftViewProps {
                slot_tag,
                project_label,
                harness_label,
            };
            (
                palette,
                owns_overview,
                active_sub,
                return_pill,
                parent_title,
                harness_brand,
                active_pid,
                hdr,
                draft,
            )
        };
        let body: AnyElement = if let Some(sub) = active_sub {
            render_subagent_transcript_view(&sub, &parent_title, &self.state, &palette)
        } else if has_loaded_turns || has_pending_send {
            let props = LoadedChatBodyProps {
                chat_id: chat_id.as_deref(),
                harness_brand,
                active_pid: active_pid.as_deref(),
                active_find,
                find_query: active_find_query,
                shimmer_phase,
            };
            render_loaded_chat_body(self, &props, &palette, &pane, cx)
        } else {
            render_draft_view(&draft_props, &self.state, &self.composer, &palette, cx)
        };
        let overview_el = owns_overview
            .then(|| render_chat_overview_overlay(&self.state, slot_tag, viewport_h, palette, cx));
        let (focus_st, focus_cid) = (self.state.clone(), chat_id);
        v_flex()
            .id(SharedString::from(format!("chat-pane-{slot_tag}")))
            .size_full()
            .on_click(move |_, _, cx| {
                if let Some(cid) = focus_cid.as_ref() {
                    focus_st.update(cx, |st, cx| st.focus_visible_chat(cid.clone(), cx));
                }
            })
            .child(hdr)
            .when_some(return_pill, |this, origin| {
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
                    .child(body)
                    .when_some(overview_el, |d, ov| d.child(ov)),
            )
    }
}

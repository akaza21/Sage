//! Agent Mode chat pane (`sage-ui-refresh` `C01`, `C09–C14`): entity, Find cache, render root.

mod approval;
mod approval_card;
mod cards;
mod draft;
mod file_edits;
pub mod format;
mod header;
mod items;
mod rollup;
mod turn;

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::v_flex;

pub use self::approval::{ApprovalOptionSpec, build_approval_options};
use self::approval::{
    deny_and_send_alternative, latest_pending_permission, latest_pending_permission_item,
};
use self::approval_card::render_docked_approval_card;
use self::draft::{DraftViewProps, render_draft_view};
use self::header::{FindMatch, collect_find_matches, render_find_bar, render_header};
use self::items::FindHighlight;
use self::turn::{TurnRenderCtx, render_turn};
use super::composer::ComposerView;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

type FindCacheKey = (Option<String>, u64, String);

pub(super) struct ChatPane {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) slot: ChatSlot,
    composer: Entity<ComposerView>,
    scroll_handle: ScrollHandle,
    find_input: Entity<InputState>,
    find_match_idx: usize,
    find_cache_key: Option<FindCacheKey>,
    find_matches: Vec<FindMatch>,
    was_find_open: bool,
    pub(super) approval_focus: FocusHandle,
    pub(super) approval_input: Entity<InputState>,
    pub(super) selected_approval_idx: usize,
    last_approval_request_id: Option<String>,
    last_chat_id: Option<String>,
    last_newest_turn_id: Option<String>,
    pub(super) expanded_thoughts: HashSet<String>,
    pub(super) expanded_rollups: HashSet<String>,
    pub(super) collapsed_live_rollups: HashSet<String>,
    pub(super) expanded_prompts: HashSet<String>,
    pub(super) expanded_shells: HashSet<String>,
    pub(super) expanded_diffs: HashSet<String>,
    pub(super) expanded_tool_groups: HashSet<String>,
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

        let state_sub = cx.observe_in(&state, window, |this, st, win, cx| {
            let open = st.read(cx).chat_find_open && this.slot == ChatSlot::Primary;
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
            InputEvent::PressEnter { .. } => {
                this.step_find_match(1, cx);
            }
            _ => {}
        });
        let approval_sub = cx.subscribe_in(
            &approval_input,
            window,
            |this, _, event: &InputEvent, win, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_pending_approval_alternative(win, cx);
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
            was_find_open: false,
            approval_focus,
            approval_input,
            selected_approval_idx: 0,
            last_approval_request_id: None,
            last_chat_id: None,
            last_newest_turn_id: None,
            expanded_thoughts: HashSet::new(),
            expanded_rollups: HashSet::new(),
            collapsed_live_rollups: HashSet::new(),
            expanded_prompts: HashSet::new(),
            expanded_shells: HashSet::new(),
            expanded_diffs: HashSet::new(),
            expanded_tool_groups: HashSet::new(),
            _subscriptions: vec![state_sub, find_sub, approval_sub],
        }
    }

    pub(super) fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find_matches.len();
        if total == 0 {
            return;
        }
        let next = if delta >= 0 {
            (self.find_match_idx + 1) % total
        } else {
            (self.find_match_idx + total - 1) % total
        };
        self.find_match_idx = next;
        if let Some(found) = self.find_matches.get(next) {
            self.scroll_handle.scroll_to_item(found.turn_idx);
        }
        cx.notify();
    }

    fn highlight_for(&self, item_idx: usize, active_item_idx: Option<usize>) -> FindHighlight {
        if self.find_matches.is_empty() {
            return FindHighlight::default();
        }
        let is_match = self.find_matches.iter().any(|m| m.item_idx == item_idx);
        FindHighlight {
            is_match,
            is_active: is_match && active_item_idx == Some(item_idx),
        }
    }

    fn sync_find_cache(
        &mut self,
        chat_id: Option<&str>,
        revision: u64,
        loaded: Option<&LoadedChat>,
        query: &str,
    ) {
        if query.is_empty() {
            self.find_matches.clear();
            self.find_cache_key = None;
            return;
        }
        let should_scroll = match &self.find_cache_key {
            Some((prev_chat, _, prev_query)) => {
                prev_chat.as_deref() != chat_id || prev_query != query
            }
            None => true,
        };
        let key = (chat_id.map(str::to_owned), revision, query.to_owned());
        if self.find_cache_key.as_ref() == Some(&key) {
            return;
        }
        self.find_matches = collect_find_matches(loaded, query);
        self.find_cache_key = Some(key);
        if self.find_match_idx >= self.find_matches.len() {
            self.find_match_idx = 0;
        }
        if should_scroll && let Some(found) = self.find_matches.get(self.find_match_idx) {
            self.scroll_handle.scroll_to_item(found.turn_idx);
        }
    }

    fn submit_pending_approval_alternative(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let target = {
            let s = self.state.read(cx);
            let chat_id = resolve_slot_chat_id(s, self.slot);
            chat_id
                .as_deref()
                .and_then(|id| s.chat_pages.get(id))
                .and_then(latest_pending_permission)
        };
        if let Some(target) = target {
            deny_and_send_alternative(&self.state, &target, &self.approval_input, win, cx);
        }
    }

    fn clear_transient_state(&mut self) {
        self.expanded_thoughts.clear();
        self.expanded_rollups.clear();
        self.collapsed_live_rollups.clear();
        self.expanded_prompts.clear();
        self.expanded_shells.clear();
        self.expanded_diffs.clear();
        self.expanded_tool_groups.clear();
        self.selected_approval_idx = 0;
        self.last_approval_request_id = None;
        self.last_newest_turn_id = None;
    }
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = cx.entity();
        let slot_tag = self.slot.tag();
        let find_query = self.find_input.read(cx).value().trim().to_lowercase();

        let (chat_id, revision, show_find) = {
            let s = self.state.read(cx);
            (
                resolve_slot_chat_id(s, self.slot),
                s.projection_revision,
                s.chat_find_open && self.slot == ChatSlot::Primary,
            )
        };
        if self.last_chat_id != chat_id {
            self.last_chat_id = chat_id.clone();
            self.clear_transient_state();
            self.approval_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
        }
        let pending_approval_id = {
            let s = self.state.read(cx);
            chat_id
                .as_deref()
                .and_then(|id| s.chat_pages.get(id))
                .and_then(latest_pending_permission_item)
                .map(|item| item.id.as_str().to_owned())
        };
        if self.last_approval_request_id != pending_approval_id {
            self.last_approval_request_id = pending_approval_id;
            self.selected_approval_idx = 0;
            self.approval_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
        }
        if show_find {
            let s = self.state.read(cx);
            let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
            self.sync_find_cache(chat_id.as_deref(), revision, loaded, &find_query);
        } else {
            self.find_matches.clear();
            self.find_cache_key = None;
        }
        let active_item_idx = self
            .find_matches
            .get(self.find_match_idx)
            .map(|m| m.item_idx);

        let s = self.state.read(cx);
        let palette = SagePalette::for_ui_theme(s.theme);
        let is_split = s.split_chats.is_some();
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let hdr = is_split.then(|| {
            render_header(
                &self.state,
                self.slot,
                s,
                chat_id.as_deref(),
                loaded,
                &palette,
            )
        });
        let draft_props = DraftViewProps {
            slot_tag,
            project_label: if s.is_active_project_private() {
                "Choose project".into()
            } else {
                s.active_project
                    .as_ref()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "Choose project".into())
            },
            harness_label: s
                .selected_harness()
                .map(|h| h.name.clone())
                .unwrap_or_else(|| "No harness".into()),
        };
        let body: AnyElement = match loaded {
            Some(chat) if !chat.view.turns.is_empty() => {
                let chat_running = chat.view.cancellable_turn_id.is_some();
                let pending_approval = latest_pending_permission_item(chat);
                let mut scroll = v_flex()
                    .id(SharedString::from(format!("chat-scroll-{slot_tag}")))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .py(px(20.0))
                    .gap(px(20.0));
                let total_turns = chat.view.turns.len();
                let newest_turn_id = chat.page.turns.as_slice().first().map(|t| t.id.as_str());
                if newest_turn_id.is_some() && newest_turn_id != self.last_newest_turn_id.as_deref()
                {
                    self.last_newest_turn_id = newest_turn_id.map(str::to_owned);
                    self.scroll_handle.scroll_to_item(total_turns - 1);
                }
                let mut base_item_idx = 0usize;
                for (display_idx, (vm, proj)) in chat
                    .view
                    .turns
                    .iter()
                    .zip(chat.page.turns.as_slice().iter())
                    .rev()
                    .enumerate()
                {
                    scroll = scroll.child(
                        div()
                            .flex_shrink_0()
                            .w_full()
                            .max_w(px(768.0))
                            .mx_auto()
                            .px(px(16.0))
                            .child(render_turn(
                                self,
                                vm,
                                proj,
                                &TurnRenderCtx {
                                    chat_id: chat_id.as_deref(),
                                    chat_running,
                                    is_latest_turn: display_idx + 1 == total_turns,
                                    base_item_idx,
                                    active_item_idx,
                                },
                                &palette,
                                &pane,
                            )),
                    );
                    base_item_idx += proj.items.as_slice().len();
                }
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(scroll)
                            .vertical_scrollbar(&self.scroll_handle),
                    )
                    .when_some(pending_approval, |col, item| {
                        col.child(render_docked_approval_card(self, item, &pane, &palette))
                    })
                    .child(self.composer.clone())
                    .into_any_element()
            }
            _ => render_draft_view(&draft_props, &self.state, &self.composer, &palette),
        };

        let focus_st = self.state.clone();
        let focus_cid = chat_id;
        v_flex()
            .id(SharedString::from(format!("chat-pane-{slot_tag}")))
            .size_full()
            .bg(palette.card)
            .on_click(move |_, _, cx| {
                if let Some(cid) = focus_cid.as_ref() {
                    focus_st.update(cx, |st, cx| {
                        if st.active_chat_id.as_deref() != Some(cid.as_str()) {
                            st.active_chat_id = Some(cid.clone());
                            cx.notify();
                        }
                    });
                }
            })
            .when_some(hdr, |this, header| this.child(header))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(body)
                    .when(show_find, |d| {
                        d.child(render_find_bar(
                            &self.state,
                            &self.find_input,
                            self.find_match_idx,
                            self.find_matches.len(),
                            &palette,
                            &pane,
                        ))
                    }),
            )
    }
}

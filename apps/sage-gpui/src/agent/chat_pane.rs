//! Agent Mode chat pane (`sage-ui-refresh` `C01`, `C09–C14`): entity, Find cache, render root.

mod approval;
mod cards;
mod draft;
mod header;
mod items;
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
use sage_acp_store::ItemContent;

use self::approval::{PermissionTarget, deny_and_send_alternative};
use self::draft::{DraftViewProps, render_draft_view};
use self::header::{render_find_bar, render_header};
use self::items::FindHighlight;
use self::turn::render_turn;
use super::composer::ComposerView;
use super::{ChatSlot, resolve_slot_chat_id};
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy)]
struct FindMatch {
    turn_idx: usize,
    item_idx: usize,
}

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
    pub(super) expanded_thoughts: HashSet<String>,
    pub(super) expanded_rollups: HashSet<String>,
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
            expanded_thoughts: HashSet::new(),
            expanded_rollups: HashSet::new(),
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
}

impl Render for ChatPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                let mut scroll = v_flex()
                    .id(SharedString::from(format!("chat-scroll-{slot_tag}")))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .py(px(20.0))
                    .gap(px(20.0));
                let mut base_item_idx = 0usize;
                for (vm, proj) in chat
                    .view
                    .turns
                    .iter()
                    .zip(chat.page.turns.as_slice().iter())
                {
                    scroll = scroll.child(
                        div()
                            .flex_shrink_0()
                            .w_full()
                            .max_w(px(640.0))
                            .mx_auto()
                            .px(px(24.0))
                            .child(render_turn(
                                self,
                                vm,
                                proj,
                                base_item_idx,
                                active_item_idx,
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

fn latest_pending_permission(loaded: &LoadedChat) -> Option<PermissionTarget> {
    loaded.page.turns.as_slice().iter().rev().find_map(|t| {
        t.items
            .as_slice()
            .iter()
            .rev()
            .find_map(PermissionTarget::from_item)
    })
}

fn collect_find_matches(loaded: Option<&LoadedChat>, needle: &str) -> Vec<FindMatch> {
    let Some(chat) = loaded else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    let mut item_idx = 0usize;
    for (turn_idx, turn) in chat.page.turns.as_slice().iter().enumerate() {
        for item in turn.items.as_slice() {
            if let ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } = &item.content
                && !text.as_str().is_empty()
                && text.as_str().to_lowercase().contains(needle)
            {
                matches.push(FindMatch { turn_idx, item_idx });
            }
            item_idx += 1;
        }
    }
    matches
}

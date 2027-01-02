use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Styled as _, Task, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use super::ChatPane;
use super::find_cache::{FindMatch, UnmountedFindParseCache, find_in_turns};
use super::folded_attempts::row_of_turn;
use super::header::slot_owns_chat_controls;
use super::md_view::FindHighlight;
use super::scroll_owner::TranscriptScrollOwner;
use super::selection_scope::SelectionScope;
use crate::agent::resolve_slot_chat_id;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::ghost_icon_button;

type FindKey = (Option<String>, u64, u64, u64, String);

pub(super) struct ChatFind {
    input: Entity<InputState>,
    query: String,
    debounce: Option<Task<()>>,
    at: usize,
    has_jumped: bool,
    waiting_step: Option<isize>,
    jump_nonce: u64,
    pub(super) opened_turn: Option<String>,
    key: Option<FindKey>,
    matches: Vec<FindMatch>,
    parsed: UnmountedFindParseCache,
    rendered_rev: u64,
    was_open: bool,
}

impl ChatFind {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ChatPane>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in chat…"));
        cx.subscribe(&input, |pane, _, event: &InputEvent, cx| match event {
            InputEvent::Change => pane.find_query_changed(cx),
            InputEvent::PressEnter { shift, .. } => {
                pane.submit_find_enter(if *shift { -1 } else { 1 }, cx);
            }
            _ => {}
        })
        .detach();
        Self {
            input,
            query: String::new(),
            debounce: None,
            at: 0,
            has_jumped: false,
            waiting_step: None,
            jump_nonce: 0,
            opened_turn: None,
            key: None,
            matches: Vec::new(),
            parsed: Default::default(),
            rendered_rev: 0,
            was_open: false,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_lowercase()
    }

    pub(super) fn query(&self) -> Option<String> {
        Some(self.query.clone()).filter(|query| !query.is_empty())
    }

    pub(super) fn current(&self) -> Option<FindMatch> {
        self.matches.get(self.at).copied()
    }

    fn forget_steps(&mut self) {
        self.debounce = None;
        self.opened_turn = None;
        (self.has_jumped, self.waiting_step) = (false, None);
        self.jump_nonce = 0;
    }

    fn forget_matches(&mut self) {
        self.matches.clear();
        self.key = None;
    }

    pub(super) fn forget_chat(&mut self, scope: SelectionScope, cx: &mut App) {
        self.forget_steps();
        self.forget_matches();
        self.query.clear();
        self.parsed.clear_scope(scope, cx);
    }

    pub(super) fn note_new_text(&mut self) -> bool {
        self.rendered_rev = self.rendered_rev.wrapping_add(1);
        self.was_open || !self.query.is_empty()
    }
}

impl ChatPane {
    pub(super) fn sync_find_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.find.was_open, open) == open {
            return;
        }
        self.find.forget_steps();
        if open {
            self.find.query = self.find.typed(cx);
            self.find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                let len = input.text().len();
                if len > 0 {
                    input.set_selected_range(0..len, cx);
                }
            });
        } else {
            TranscriptScrollOwner::disarm_find_reveal(self.scope(), cx);
        }
    }

    fn find_query_changed(&mut self, cx: &mut Context<Self>) {
        let next = self.find.typed(cx);
        if next == self.find.query && self.find.debounce.is_none() {
            return;
        }
        TranscriptScrollOwner::disarm_find_reveal(self.scope(), cx);
        self.find.forget_steps();
        self.find.at = 0;
        if next.is_empty() {
            self.find.query.clear();
            self.find.forget_matches();
            return cx.notify();
        }
        self.find.debounce = Some(cx.spawn(async move |pane, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let _ = pane.update(cx, |pane, cx| {
                pane.find.debounce = None;
                pane.take_typed_query(cx);
                pane.find.waiting_step = Some(1);
                cx.notify();
            });
        }));
    }

    fn take_typed_query(&mut self, cx: &App) {
        let typed = self.find.typed(cx);
        if self.find.query != typed {
            self.find.query = typed;
            (self.find.at, self.find.has_jumped) = (0, false);
        }
    }

    fn submit_find_enter(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.find.debounce = None;
        self.take_typed_query(cx);
        let state = self.state.read(cx);
        let revision = state.projection_revision;
        let chat_id = resolve_slot_chat_id(state, self.slot);
        self.find_matches(chat_id.as_deref(), revision, cx);
        if self.find.matches.is_empty() {
            self.find.waiting_step = (!self.find.query.is_empty()).then_some(delta);
            self.find.has_jumped = false;
            return cx.notify();
        }
        self.find.waiting_step = None;
        self.step_find_match(delta, cx);
    }

    /// Prepares the matches for this frame, and answers an Enter that came before any was found.
    pub(super) fn sync_find(
        &mut self,
        is_shown: bool,
        chat_id: Option<&str>,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        if !is_shown {
            self.find.forget_matches();
            self.find.parsed.clear();
            return;
        }
        self.find_matches(chat_id, revision, cx);
        if let Some(delta) = self.find.waiting_step.take() {
            self.step_find_match(delta, cx);
        }
    }

    fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find.matches.len();
        if total == 0 {
            return;
        }
        if std::mem::replace(&mut self.find.has_jumped, true) || delta < 0 {
            let next = self.find.at + total;
            self.find.at = next.saturating_add_signed(delta) % total;
        }
        let Some(found) = self.find.current() else {
            return;
        };
        self.find.opened_turn = self.turn_to_open_for(found, cx);
        self.stop_following();
        self.find.jump_nonce = self.find.jump_nonce.wrapping_add(1);
        if found.is_user_prompt {
            let state = self.state.read(cx);
            let chat = self.last_chat_id.as_ref();
            let chat = chat.and_then(|id| state.chat_pages.get(id));
            let row = chat.map_or(found.turn_idx, |chat| {
                let turns = self.earlier_turns.chronological_turns(chat);
                row_of_turn(&turns, found.turn_idx, state.transcript_display)
            });
            self.jump_to_row(row + self.turn_window.first_row, cx);
        } else {
            TranscriptScrollOwner::arm_find_reveal(self.scope(), cx);
        }
        cx.notify();
    }

    fn turn_to_open_for(&self, found: FindMatch, cx: &App) -> Option<String> {
        if found.is_user_prompt {
            return None;
        }
        let state = self.state.read(cx);
        let chat = state.chat_pages.get(self.last_chat_id.as_deref()?)?;
        let turns = self.earlier_turns.chronological_turns(chat);
        let earlier = turns.get(..found.turn_idx)?;
        let items_before: usize = (earlier.iter())
            .map(|(_, turn, _)| turn.items.as_slice().len())
            .sum();
        let (view, turn, _) = turns.get(found.turn_idx)?;
        let ix = found.item_idx.checked_sub(items_before)?;
        let item = &turn.items.as_slice().get(ix)?.id;
        let is_folded = view.final_answer_id.as_ref() != Some(item)
            && !view.always_visible_item_ids.contains(item)
            && view.working_item_ids.contains(item);
        is_folded.then(|| format!("{}-turn-{}", self.slot.tag(), turn.id.as_str()))
    }

    pub(super) fn highlight_for<'a>(
        &self,
        item_idx: usize,
        active: Option<FindMatch>,
        query: Option<&'a str>,
    ) -> FindHighlight<'a> {
        let matches = &self.find.matches;
        let is_match = matches.binary_search_by_key(&item_idx, |found| found.item_idx);
        let Some(query) = query.filter(|_| is_match.is_ok()) else {
            return FindHighlight::default();
        };
        FindHighlight {
            query: Some(query),
            active: active
                .filter(|found| found.item_idx == item_idx)
                .map(|found| (found.seg_idx, found.occurrence_in_item)),
            jump_nonce: self.find.jump_nonce,
        }
    }

    fn find_matches(&mut self, chat_id: Option<&str>, revision: u64, cx: &mut Context<Self>) {
        let find = &mut self.find;
        if find.query.is_empty() {
            return find.forget_matches();
        }
        let key = (
            chat_id.map(str::to_owned),
            revision,
            self.earlier_turns.revision,
            find.rendered_rev,
            find.query.clone(),
        );
        if find.key.as_ref() == Some(&key) {
            return;
        }
        let scope = SelectionScope::chat(self.slot.tag());
        let state = self.state.read(cx);
        let chat = chat_id.and_then(|id| state.chat_pages.get(id));
        let turns = chat.map(|chat| self.earlier_turns.chronological_turns(chat));
        let turns = turns.unwrap_or_default();
        let (mut matches, unread) = find_in_turns(&turns, &find.query, scope, &mut find.parsed, cx);
        if !unread.is_empty() {
            for item in unread {
                matches.extend(find.parsed.find_in(item, &find.query, scope, cx));
            }
            matches.sort_by_key(|m| (m.item_idx, m.seg_idx, m.occurrence_in_item));
        }
        find.matches = matches;
        find.key = Some(key);
        if find.at >= find.matches.len() {
            find.at = 0;
        }
        if find.matches.is_empty() {
            find.opened_turn = None;
        }
    }

    pub(super) fn find_is_shown(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        let chat_id = resolve_slot_chat_id(state, self.slot);
        state.chat_find_open && slot_owns_chat_controls(state, self.slot, chat_id.as_deref())
    }

    fn has_unloaded_history(&self, cx: &App) -> bool {
        let chat = self.last_chat_id.as_ref();
        let chat = chat.and_then(|id| self.state.read(cx).chat_pages.get(id));
        self.earlier_turns.has_newer_unloaded()
            || chat.is_some_and(|chat| {
                (self.earlier_turns.effective_next_cursor(&chat.page)).is_some()
            })
    }

    pub(super) fn render_find_bar(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let total = self.find.matches.len();
        let number = if total == 0 { 0 } else { self.find.at + 1 };
        let of_total = (total > 0).then(|| format!(" of {total}"));
        let loaded = if self.has_unloaded_history(cx) {
            " (loaded)"
        } else {
            ""
        };
        let step = |id, icon, label, delta| {
            ghost_icon_button(id, icon, label)
                .on_click(cx.listener(move |pane, _, _, cx| pane.step_find_match(delta, cx)))
        };
        h_flex()
            .id("chat-find-bar")
            .debug_selector(|| "chat-find-bar".into())
            .w_full()
            .flex_shrink_0()
            .h(px(38.0))
            .px(px(14.0))
            .gap(px(8.0))
            .justify_end()
            .bg(palette.surface_elevated)
            .border_b_1()
            .border_color(palette.hairline)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Icon::new(IconName::Search)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .debug_selector(|| "chat-find-input".into())
                    .flex_1()
                    .max_w(px(280.0))
                    .min_w(px(40.0))
                    .child(
                        Input::new(&self.find.input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .text_size(ui_px(13.0))
                            .p_0(),
                    ),
            )
            .child(
                div()
                    .px(px(4.0))
                    .min_w_0()
                    .truncate()
                    .text_size(ui_px(12.0))
                    .text_color(palette.text_muted)
                    .child(format!("{number}{}{loaded}", of_total.unwrap_or_default())),
            )
            .child(step("find-prev", IconName::ChevronUp, "Previous match", -1))
            .child(step("find-next", IconName::ChevronDown, "Next match", 1))
            .child(
                ghost_icon_button("find-close", IconName::Close, "Close search").on_click(
                    cx.listener(|pane, _, _, cx| {
                        pane.state.update(cx, |state, cx| {
                            state.chat_find_open = false;
                            cx.notify();
                        });
                    }),
                ),
            )
    }
}

mod buttons;
mod jump;
mod place;
mod rail;

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, ParentElement as _, Render, ScrollHandle,
    StyleRefinement, Styled as _, Task, WeakEntity, Window, div, prelude::*,
};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::{SentMessage, TurnProjection, load_sent_messages};
use sage_ui_model::TurnViewModel;

pub(crate) use self::jump::MessageStep;
pub(super) use self::jump::{JumpLoad, load_page};
pub(super) use self::place::SPACE_ABOVE_MESSAGE;
use self::place::{Chosen, Place};
use super::folded_attempts::compute_retry_folding;
use super::{ChatPane, ChatSlot};
use crate::popover::BoundsCell;
use crate::state::WorkbenchState;
use crate::ui::cached_unless_screen_reader;

pub(super) type ShownTurn<'a> = (&'a TurnViewModel, &'a TurnProjection);

pub(super) struct MessageMarks {
    pane: WeakEntity<ChatPane>,
    state: Entity<WorkbenchState>,
    slot: ChatSlot,
    chat_id: String,
    pub(super) is_subagent: bool,
    pub(super) subagent_jump: Option<String>,
    turns_key: u64,
    newest_key: u64,
    stored: Vec<SentMessage>,
    loaded: Vec<SentMessage>,
    messages: Vec<SentMessage>,
    by_turn: HashMap<String, Range<usize>>,
    rows: Vec<(Range<usize>, usize)>,
    scroll: ScrollHandle,
    place: Place,
    chosen: Option<Chosen>,
    pointed: Option<usize>,
    is_pointed_by_key: bool,
    last_pointed: Option<usize>,
    visits: usize,
    rail_bounds: BoundsCell,
    focus_handle: FocusHandle,
    loading: Option<Task<()>>,
}

fn key_of<'a>(chat_id: &str, turns: impl Iterator<Item = ShownTurn<'a>>) -> u64 {
    let mut key = DefaultHasher::new();
    chat_id.hash(&mut key);
    for (view, turn) in turns {
        let id = turn.id.as_str();
        (id, view.prompt_item_ids.len(), view.terminal).hash(&mut key);
    }
    key.finish()
}

fn messages_in((view, turn): ShownTurn<'_>) -> impl Iterator<Item = SentMessage> {
    let items = turn.items.as_slice();
    let sent = view.prompt_item_ids.iter();
    let sent = sent.filter_map(move |id| items.iter().find(|item| item.id == *id));
    sent.filter_map(|item| SentMessage::from_item(item, false))
}

impl MessageMarks {
    pub(super) fn beside(
        pane: &Entity<ChatPane>,
        state: &Entity<WorkbenchState>,
        slot: ChatSlot,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self::new(pane.downgrade(), state.clone(), slot, cx))
    }

    fn new(
        pane: WeakEntity<ChatPane>,
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            pane,
            state,
            slot,
            chat_id: String::new(),
            is_subagent: false,
            subagent_jump: None,
            turns_key: 0,
            newest_key: 0,
            stored: Vec::new(),
            loaded: Vec::new(),
            messages: Vec::new(),
            by_turn: HashMap::new(),
            rows: Vec::new(),
            scroll: ScrollHandle::new(),
            place: Place::default(),
            chosen: None,
            pointed: None,
            is_pointed_by_key: false,
            last_pointed: None,
            visits: 0,
            rail_bounds: BoundsCell::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            loading: None,
        }
    }

    pub(super) fn pane(&self) -> WeakEntity<ChatPane> {
        self.pane.clone()
    }

    pub(super) fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    pub(super) fn render_over(marks: &Entity<Self>, window: &Window) -> AnyElement {
        let over = StyleRefinement::default().absolute().inset_0();
        cached_unless_screen_reader(marks.clone(), over, window)
    }

    fn open(&mut self, chat_id: &str, is_subagent: bool, cx: &mut Context<Self>) {
        if self.chat_id != chat_id || self.is_subagent != is_subagent {
            *self = Self {
                chat_id: chat_id.to_owned(),
                is_subagent,
                focus_handle: self.focus_handle.clone(),
                ..Self::new(self.pane.clone(), self.state.clone(), self.slot, cx)
            };
        }
    }

    pub(super) fn show_subagent(
        &mut self,
        chat_id: &str,
        turns: &[ShownTurn<'_>],
        cx: &mut Context<Self>,
    ) {
        self.open(chat_id, true, cx);
        let turns_key = key_of(chat_id, turns.iter().copied());
        if self.turns_key != turns_key {
            self.turns_key = turns_key;
            self.loaded = turns.iter().copied().flat_map(messages_in).collect();
            self.merge(cx);
        }
    }

    fn merge(&mut self, cx: &mut Context<Self>) {
        let stored: HashSet<_> = self.stored.iter().map(|sent| &sent.item_id).collect();
        let loaded: HashSet<_> = self.loaded.iter().map(|sent| &sent.item_id).collect();
        let is_stored = |sent: &SentMessage| stored.contains(&sent.item_id);
        let first_stored = self.loaded.iter().position(is_stored).unwrap_or(0);
        let (inherited, own) = self.loaded.split_at(first_stored);
        let is_shown = |(ix, sent): &(usize, &SentMessage)| {
            let is_same = |next: &SentMessage| next.text == sent.text;
            let was_sent_again = sent.was_cut_short && self.stored.get(ix + 1).is_some_and(is_same);
            !was_sent_again || loaded.contains(&sent.item_id)
        };
        let known = self.stored.iter().enumerate().filter(is_shown);
        let messages: Vec<_> = (inherited.iter())
            .chain(known.map(|(_, sent)| sent))
            .chain(own.iter().filter(|sent| !is_stored(sent)))
            .cloned()
            .collect();
        if messages == self.messages {
            return;
        }
        self.messages = messages;
        (self.pointed, self.last_pointed) = (None, None);
        self.by_turn.clear();
        for (ix, sent) in self.messages.iter().enumerate() {
            let turn = self.by_turn.entry(sent.turn_id.clone());
            turn.or_insert(ix..ix).end = ix + 1;
        }
        cx.notify();
    }

    fn load_stored(&mut self, project: SageProjectId, chat: SageChatId, cx: &mut Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        self.loading = Some(cx.spawn(async move |marks, cx| {
            let stored = cx
                .background_executor()
                .spawn(async move { load_sent_messages(runtime.database(), &project, &chat) })
                .await;
            let stored = match stored {
                Ok(stored) => stored,
                Err(error) => {
                    tracing::warn!(%error, "only loaded messages have a mark");
                    return;
                }
            };
            let _ = marks.update(cx, |marks, cx| {
                marks.stored = stored;
                marks.merge(cx);
                let _ = marks.pane.update(cx, |_, cx| cx.notify());
            });
        }));
    }
}

impl ChatPane {
    pub(super) fn sync_message_marks(&self, chat_id: Option<&str>, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(chat) = chat_id.and_then(|id| state.chat_pages.get(id)) else {
            return;
        };
        let (project, chat_id) = (chat.page.project_id.clone(), chat.page.chat_id.clone());
        let turns = self.earlier_turns.chronological_turns(chat);
        let shown = turns.iter().map(|(view, turn, _)| (*view, *turn));
        let turns_key = key_of(chat_id.as_str(), shown);
        if self.message_marks.read(cx).turns_key == turns_key {
            return;
        }
        let folded = compute_retry_folding(&turns).folded_into_next;
        let loaded = (turns.iter().zip(folded))
            .filter(|(_, is_folded)| !is_folded)
            .flat_map(|((view, turn, _), _)| messages_in((view, turn)))
            .collect();
        let newest = chat.view.turns.iter().zip(chat.page.turns.as_slice());
        let newest_key = key_of(chat_id.as_str(), newest);
        self.message_marks.update(cx, |marks, cx| {
            marks.open(chat_id.as_str(), false, cx);
            marks.turns_key = turns_key;
            marks.loaded = loaded;
            marks.merge(cx);
            if marks.newest_key != newest_key {
                marks.newest_key = newest_key;
                marks.load_stored(project, chat_id, cx);
            }
        });
    }
}

impl Render for MessageMarks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(self.render_rail(window, cx))
            .children(self.render_buttons(cx))
    }
}

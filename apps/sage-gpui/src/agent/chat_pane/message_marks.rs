mod buttons;
mod jump;
mod place;
mod rail;

use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, ParentElement as _, Render, ScrollHandle,
    StyleRefinement, Styled as _, Task, WeakEntity, Window, div, prelude::*,
};
use sage_acp_store::{SentMessage, TurnProjection, load_sent_messages};
use sage_ui_model::TurnViewModel;

pub(crate) use self::jump::GoToMessage;
pub(super) use self::jump::load_page;
use self::place::Place;
pub(super) use self::place::SPACE_ABOVE_MESSAGE;
use super::{ChatPane, ChatSlot};
use crate::popover::BoundsCell;
use crate::state::WorkbenchState;
use crate::ui::cached_unless_screen_reader;

type NewMessages = (u64, Vec<SentMessage>);
pub(super) type ShownTurn<'a> = (&'a TurnViewModel, &'a TurnProjection);

pub(super) struct MessageMarks {
    pane: WeakEntity<ChatPane>,
    state: Entity<WorkbenchState>,
    slot: ChatSlot,
    chat: (String, bool),
    pub(super) subagent_jump: Option<String>,
    turns_key: u64,
    stored: Vec<SentMessage>,
    loaded: Vec<SentMessage>,
    messages: Vec<SentMessage>,
    rows: Vec<(usize, usize)>,
    pub(super) scroll: ScrollHandle,
    place: Place,
    chosen: Option<(usize, Option<gpui::Pixels>)>,
    pointed: Option<usize>,
    last_pointed: Option<usize>,
    visits: usize,
    rail_bounds: BoundsCell,
    focus_handle: FocusHandle,
    loading: Option<Task<()>>,
}

fn messages_in(&(view, turn): &ShownTurn<'_>) -> impl Iterator<Item = SentMessage> {
    let items = turn.items.as_slice();
    let sent = view.prompt_item_ids.iter();
    let sent = sent.filter_map(move |id| items.iter().find(|item| item.id == *id));
    sent.filter_map(SentMessage::from_item)
}

impl MessageMarks {
    pub(super) fn beside(
        pane: &Entity<ChatPane>,
        state: &Entity<WorkbenchState>,
        slot: ChatSlot,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self {
            pane: pane.downgrade(),
            state: state.clone(),
            slot,
            chat: Default::default(),
            subagent_jump: None,
            turns_key: 0,
            stored: Vec::new(),
            loaded: Vec::new(),
            messages: Vec::new(),
            rows: Vec::new(),
            scroll: ScrollHandle::new(),
            place: Place::default(),
            chosen: None,
            pointed: None,
            last_pointed: None,
            visits: 0,
            rail_bounds: BoundsCell::default(),
            focus_handle: cx.focus_handle().tab_stop(true),
            loading: None,
        })
    }

    pub(super) fn render_over(marks: &Entity<Self>, window: &Window) -> AnyElement {
        let over = StyleRefinement::default().absolute().inset_0();
        cached_unless_screen_reader(marks.clone(), over, window)
    }

    fn is_subagent(&self) -> bool {
        self.chat.1
    }

    /// The messages in `turns`, unless the marks already show them.
    pub(super) fn new_in(
        &self,
        chat: (&str, bool),
        turns: &[ShownTurn<'_>],
    ) -> Option<NewMessages> {
        let mut key = DefaultHasher::new();
        chat.hash(&mut key);
        for (view, turn) in turns {
            (turn.id.as_str(), view.prompt_item_ids.len()).hash(&mut key);
        }
        let key = key.finish();
        (self.turns_key != key).then(|| (key, turns.iter().flat_map(messages_in).collect()))
    }

    pub(super) fn show(
        &mut self,
        chat: (&str, bool),
        (turns_key, loaded): NewMessages,
        cx: &mut Context<Self>,
    ) {
        if (self.chat.0.as_str(), self.chat.1) != chat {
            self.chat = (chat.0.to_owned(), chat.1);
            self.scroll = ScrollHandle::new();
            self.stored.clear();
            (self.subagent_jump, self.chosen, self.loading) = (None, None, None);
            (self.pointed, self.last_pointed) = (None, None);
        }
        (self.turns_key, self.loaded) = (turns_key, loaded);
        self.merge(cx);
    }

    fn merge(&mut self, cx: &mut Context<Self>) {
        let stored: HashSet<_> = self.stored.iter().map(|sent| &sent.item_id).collect();
        let is_stored = |sent: &&SentMessage| stored.contains(&sent.item_id);
        let first_stored = self.loaded.iter().position(|sent| is_stored(&sent));
        let (inherited, own) = self.loaded.split_at(first_stored.unwrap_or(0));
        let new = own.iter().filter(|sent| !is_stored(sent));
        let messages = inherited.iter().chain(&self.stored).chain(new);
        self.messages = messages.cloned().collect();
        cx.notify();
    }
}

impl ChatPane {
    pub(super) fn sync_message_marks(&self, chat_id: Option<&str>, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(chat) = chat_id.and_then(|id| state.chat_pages.get(id)) else {
            return;
        };
        let (project, chat_id) = (chat.page.project_id.clone(), chat.page.chat_id.clone());
        let host_id = state.active_host_id();
        let runtime = state.runtime.clone();
        let turns = self.earlier_turns.chronological_turns(chat);
        let turns: Vec<_> = turns.iter().map(|(view, turn, _)| (*view, *turn)).collect();
        let marks = self.message_marks.read(cx);
        let Some(new) = marks.new_in((chat_id.as_str(), false), &turns) else {
            return;
        };
        self.message_marks.update(cx, |marks, cx| {
            marks.show((chat_id.as_str(), false), new, cx);
            if !host_id.is_local() {
                return;
            }
            let stored = cx.background_spawn(async move {
                load_sent_messages(runtime.engine().database(), &project, &chat_id)
            });
            marks.loading = Some(cx.spawn(async move |marks, cx| match stored.await {
                Ok(stored) => {
                    let _ = marks.update(cx, |marks, cx| {
                        marks.stored = stored;
                        marks.merge(cx);
                        let _ = marks.pane.update(cx, |_, cx| cx.notify());
                    });
                }
                Err(error) => tracing::warn!(%error, "only loaded messages have a mark"),
            }));
        });
    }
}

impl Render for MessageMarks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(self.render_rail(window, cx))
            .child(self.render_buttons(cx))
    }
}

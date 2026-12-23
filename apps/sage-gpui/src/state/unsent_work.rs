use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gpui::{AppContext as _, Context};
use sage_core::time::now_millis;
use sage_workbench_store::{SettingsStore, UnsentWorkRow};

mod body;

use super::{
    ComposerAttachment, ComposerContextChip, NEW_THREAD_KEY, PendingSendSnapshot, QueuedPrompt,
    WorkbenchState,
};

const SAVE_DELAY: Duration = Duration::from_secs(1);
const TEXT: &str = "text";
const TEXT_TYPED_DURING_SEND: &str = "text:next";
const EXTRAS: &str = "extras";
const SENDING: &str = "sending";
const UNKNOWN: u64 = 0;

type Key = (String, String);
type Body = Box<dyn FnOnce() -> String + Send>;

#[derive(Default)]
pub(super) struct UnsentWork {
    saved: HashMap<Key, u64>,
    sending: HashMap<String, Sending>,
    writer: Writer,
    save_scheduled: bool,
}

struct Sending {
    since: i64,
    queued: Option<QueuedPrompt>,
}

struct Change {
    key: Key,
    body: Option<Body>,
}

enum Part<'a> {
    Text(Cow<'a, str>),
    Extras(&'a [ComposerAttachment], &'a [ComposerContextChip]),
    Queued(&'a QueuedPrompt),
    Sending(&'a Sending),
}

impl Part<'_> {
    fn signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Text(text) => text.hash(&mut hasher),
            Self::Extras(attachments, chips) => {
                attachments.iter().for_each(|a| a.id.hash(&mut hasher));
                chips
                    .iter()
                    .for_each(|chip| (&chip.id, &chip.payload).hash(&mut hasher));
            }
            Self::Queued(queued) => queued.id.hash(&mut hasher),
            Self::Sending(sending) => sending.since.hash(&mut hasher),
        }
        hasher.finish()
    }

    fn body(self) -> Body {
        match self {
            Self::Text(text) => {
                let text = text.into_owned();
                Box::new(move || text)
            }
            Self::Extras(attachments, chips) => {
                let (attachments, chips) = (attachments.to_vec(), chips.to_vec());
                Box::new(move || body::extras(&attachments, &chips))
            }
            Self::Queued(queued) => {
                let queued = queued.clone();
                Box::new(move || body::queued(&queued))
            }
            Self::Sending(Sending { since, queued }) => {
                let text = body::sending(*since, queued.as_ref().map(|queued| queued.id));
                Box::new(move || text)
            }
        }
    }
}

#[derive(Clone, Default)]
struct Writer {
    waiting: Arc<Mutex<Vec<Change>>>,
    writing: Arc<Mutex<()>>,
}

impl Writer {
    fn waiting(&self) -> MutexGuard<'_, Vec<Change>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_waiting(&self, settings: &SettingsStore) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = std::mem::take(&mut *self.waiting());
        write(settings, changes);
    }

    fn write_first(&self, settings: &SettingsStore, changes: Vec<Change>) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.waiting()
            .retain(|old| changes.iter().all(|new| new.key != old.key));
        write(settings, changes);
    }
}

fn write(settings: &SettingsStore, changes: Vec<Change>) {
    if changes.is_empty() {
        return;
    }
    let rows: Vec<_> = changes
        .into_iter()
        .map(|change| UnsentWorkRow {
            chat_id: change.key.0,
            part: change.key.1,
            body: change.body.map(|body| body()),
        })
        .collect();
    if let Err(error) = settings.save_unsent_work(rows) {
        tracing::warn!(%error, "unsent work could not be saved");
    }
}

fn queued_part(queue_id: u64) -> String {
    format!("queued:{queue_id:020}")
}

impl WorkbenchState {
    pub(crate) fn keep_unsent_work(&mut self, cx: &mut Context<Self>) {
        let restored: Vec<_> = self
            .composer_context_chips
            .iter()
            .flat_map(|(chat, chips)| chips.iter().map(move |chip| (chat, chip)))
            .map(|(chat, chip)| (chat.clone(), chip.id.clone(), chip.images.clone()))
            .collect();
        for (chat, chip, images) in restored {
            self.decode_thumbnails(chat, chip, images, cx);
        }
        cx.observe_self(|state, cx| state.save_unsent_work_soon(cx))
            .detach();
    }

    pub(crate) fn save_unsent_work_soon(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.async_refresh.unsent.save_scheduled, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |state, cx| {
                state.async_refresh.unsent.save_scheduled = false;
                if state.queue_unsent_changes() {
                    let (writer, runtime) = (
                        state.async_refresh.unsent.writer.clone(),
                        state.runtime.clone(),
                    );
                    cx.background_spawn(async move { writer.write_waiting(runtime.settings()) })
                        .detach();
                }
            });
        })
        .detach();
    }

    pub(super) fn save_unsent_work_now(&mut self) {
        self.queue_unsent_changes();
        self.async_refresh
            .unsent
            .writer
            .write_waiting(self.runtime.settings());
    }

    pub(super) fn mark_sending(&mut self, chat_key: &str, queued: Option<QueuedPrompt>) {
        self.async_refresh.unsent.sending.remove(chat_key);
        self.forget_ended_sends();
        let sending = &self.async_refresh.unsent.sending;
        let is_ended = |(chat, part): &Key| part == SENDING && !sending.contains_key(chat);
        let replaces_mark = self.async_refresh.unsent.saved.keys().any(is_ended);
        let sending = Sending {
            since: now_millis(),
            queued,
        };
        if replaces_mark {
            self.async_refresh
                .unsent
                .sending
                .insert(chat_key.to_owned(), sending);
            return self.save_unsent_work_now();
        }
        let key = (self.saved_chat(chat_key), SENDING.to_owned());
        let mark = Change {
            key: key.clone(),
            body: Some(Part::Sending(&sending).body()),
        };
        self.async_refresh.unsent.saved.insert(key, UNKNOWN);
        self.async_refresh
            .unsent
            .sending
            .insert(chat_key.to_owned(), sending);
        let settings = self.runtime.settings();
        self.async_refresh
            .unsent
            .writer
            .write_first(settings, vec![mark]);
    }

    fn saved_chat(&self, chat_key: &str) -> String {
        let has_no_chat_yet = self
            .pending_send_turns
            .get(chat_key)
            .is_some_and(|turn| turn.client_intent_id == chat_key);
        if has_no_chat_yet {
            format!("{NEW_THREAD_KEY}{chat_key}")
        } else {
            chat_key.to_owned()
        }
    }

    pub(super) fn forget_steered_prompt(&mut self, chat_id: &str, queue_id: u64) {
        let removals = [queued_part(queue_id), TEXT.to_owned(), EXTRAS.to_owned()]
            .map(|part| (chat_id.to_owned(), part))
            .map(|key| {
                self.async_refresh.unsent.saved.remove(&key);
                Change { key, body: None }
            });
        let settings = self.runtime.settings();
        self.async_refresh
            .unsent
            .writer
            .write_first(settings, removals.into());
    }

    fn forget_ended_sends(&mut self) {
        self.async_refresh
            .unsent
            .sending
            .retain(|chat, _| self.pending_sends.contains_key(chat));
    }

    fn queue_unsent_changes(&mut self) -> bool {
        self.forget_ended_sends();
        let mut saved = HashMap::new();
        let mut changes = Vec::new();
        for (key, part) in self.unsent_parts() {
            let signature = part.signature();
            if self.async_refresh.unsent.saved.get(&key) != Some(&signature) {
                changes.push(Change {
                    key: key.clone(),
                    body: Some(part.body()),
                });
            }
            saved.insert(key, signature);
        }
        let old = std::mem::replace(&mut self.async_refresh.unsent.saved, saved);
        let gone = old
            .into_keys()
            .filter(|key| !self.async_refresh.unsent.saved.contains_key(key));
        changes.extend(gone.map(|key| Change { key, body: None }));
        let changed = !changes.is_empty();
        self.async_refresh.unsent.writer.waiting().extend(changes);
        changed
    }

    fn unsent_parts(&self) -> Vec<(Key, Part<'_>)> {
        let chats: HashSet<&String> = self
            .composer_drafts
            .keys()
            .chain(self.restored_drafts.keys())
            .chain(self.composer_attachments.keys())
            .chain(self.composer_context_chips.keys())
            .chain(self.queued_prompts.keys())
            .chain(self.async_refresh.unsent.sending.keys())
            .collect();
        let mut parts = Vec::new();
        for chat in chats {
            let saved_chat = self.saved_chat(chat);
            let mut add = |part: String, body| parts.push(((saved_chat.clone(), part), body));
            let mut attached = (self.attachments_for(chat), self.context_chips_for(chat));
            let mut text_part = TEXT;
            let sending = self.async_refresh.unsent.sending.get(chat);
            if let Some(sending) = sending {
                add(SENDING.to_owned(), Part::Sending(sending));
                if let Some(queued) = &sending.queued {
                    add(queued_part(queued.id), Part::Queued(queued));
                } else if let Some(PendingSendSnapshot {
                    raw_draft,
                    attachments,
                    chips,
                }) = self.pending_sends.get(chat)
                {
                    text_part = TEXT_TYPED_DURING_SEND;
                    attached = (attachments, chips);
                    if !raw_draft.is_empty() {
                        add(TEXT.to_owned(), Part::Text(raw_draft.into()));
                    }
                }
            }
            let typed = self.typed_text(chat);
            if !typed.is_empty() {
                add(text_part.to_owned(), Part::Text(typed));
            }
            let (attachments, chips) = attached;
            if !attachments.is_empty() || !chips.is_empty() {
                add(EXTRAS.to_owned(), Part::Extras(attachments, chips));
            }
            let sending_id = sending.and_then(|s| Some(s.queued.as_ref()?.id));
            for queued in self.queued_prompts_for(chat) {
                if !queued.steering && Some(queued.id) != sending_id {
                    add(queued_part(queued.id), Part::Queued(queued));
                }
            }
        }
        parts
    }

    fn typed_text(&self, chat_key: &str) -> Cow<'_, str> {
        let draft = self.composer_drafts.get(chat_key).map(String::as_str);
        let restored = self.restored_drafts.get(chat_key).map(String::as_str);
        match (restored, draft.filter(|draft| !draft.trim().is_empty())) {
            (Some(restored), Some(draft)) => format!("{restored}\n\n{draft}").into(),
            (text, None) | (None, text) => text.unwrap_or_default().into(),
        }
    }

    pub(super) fn restore_unsent_work(&mut self) {
        let rows = match self.runtime.settings().unsent_work() {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(%error, "unsent work could not be read");
                return;
            }
        };
        let mut sent = HashSet::new();
        for row in rows.iter().filter(|row| row.part == SENDING) {
            let Some((since, queue_id)) = row.body.as_deref().and_then(body::read_sending) else {
                continue;
            };
            if self.runtime.turn_started_since(&row.chat_id, since) {
                let parts = queue_id.map_or_else(
                    || vec![TEXT.to_owned(), EXTRAS.to_owned()],
                    |id| vec![queued_part(id)],
                );
                sent.extend(parts.into_iter().map(|part| (row.chat_id.clone(), part)));
            }
        }
        for row in rows {
            let key = (row.chat_id, row.part);
            let body = row.body.unwrap_or_default();
            if !sent.contains(&key) {
                self.restore_unsent_part(&key.0, &key.1, body);
            }
            self.async_refresh.unsent.saved.insert(key, UNKNOWN);
        }
    }

    fn restore_unsent_part(&mut self, chat: &str, part: &str, body: String) {
        let chat = if chat.starts_with(NEW_THREAD_KEY) {
            NEW_THREAD_KEY
        } else {
            chat
        };
        match part {
            TEXT | TEXT_TYPED_DURING_SEND => {
                let draft = self.composer_drafts.entry(chat.to_owned()).or_default();
                if !draft.is_empty() {
                    draft.push_str("\n\n");
                }
                draft.push_str(&body);
            }
            EXTRAS => {
                let (mut attachments, mut chips) = body::read_extras(&body);
                for attachment in &mut attachments {
                    attachment.id = self.next_attachment_id();
                }
                for chip in &mut chips {
                    chip.id = self.next_context_chip_id();
                }
                self.composer_attachments
                    .entry(chat.to_owned())
                    .or_default()
                    .extend(attachments);
                self.composer_context_chips
                    .entry(chat.to_owned())
                    .or_default()
                    .extend(chips);
            }
            _ => {
                if let Some(mut queued) = body::read_queued(&body) {
                    queued.id = self.next_queue_id;
                    self.next_queue_id += 1;
                    self.queued_prompts
                        .entry(chat.to_owned())
                        .or_default()
                        .push(queued);
                }
            }
        }
    }
}

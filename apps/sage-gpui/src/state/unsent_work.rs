use sage_core::sync::lock;
use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::time::Duration;

use gpui::{AppContext as _, Context};
use sage_core::time::now_millis;

mod body;
mod commit_message;
mod restore;
mod target;
mod writer;

use self::writer::{Change, NotKept, Writer};

use super::{
    ComposerAttachment, ComposerContextChip, NEW_THREAD_KEY, QueuedPrompt, WorkbenchState,
    is_unsent_key,
};
use crate::runtime::{SaveFirst, SendPromptRequest};

const SAVE_DELAY: Duration = Duration::from_secs(1);
const TEXT: &str = "text";
const TEXT_TYPED_DURING_SEND: &str = "text:next";
const ATTACHMENT: &str = "attachment:";
const CHIP: &str = "chip:";
const QUEUED: &str = "queued:";
const SENDING: &str = "sending";
const TARGET: &str = "target";
const HOST: &str = "host";
const SEND_ERROR: &str = "error";
const COMMIT_MESSAGE: &str = "commit:";
const UNKNOWN: u64 = 0;
const TOO_LARGE: &str =
    "Some of your unsent images or files are too large to keep. If Sage quits, they will be gone.";
const NOT_SAVED: &str = "Unsent work could not be saved. If Sage quits now, it will be lost. Sage tries again when you change something.";

type Key = (String, String);
type Body = Box<dyn FnOnce() -> String + Send>;

#[derive(Default)]
pub(super) struct UnsentWork {
    saved: HashMap<Key, u64>,
    restored_remote_hosts: HashSet<sage_host_protocol::id::HostInstanceId>,
    commit_messages: HashMap<String, (String, String)>,
    merge_messages: HashMap<String, String>,
    sending: HashMap<String, Sending>,
    too_large: HashSet<Key>,
    warned: HashSet<String>,
    writer: Writer,
    save_scheduled: bool,
    pub(super) edited_places: HashMap<String, u64>,
}

struct Sending {
    since: i64,
    queued: Option<QueuedPrompt>,
}

enum Part<'a> {
    Text(Cow<'a, str>),
    Attachment(&'a ComposerAttachment),
    Chip(&'a ComposerContextChip),
    Queued(&'a QueuedPrompt),
    QueuedImage(&'a body::RawImage),
    Sending(i64, Vec<String>),
}

impl Part<'_> {
    fn signature(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Text(text) => text.hash(&mut hasher),
            Self::Chip(chip) => chip.payload.hash(&mut hasher),
            Self::Sending(since, _) => since.hash(&mut hasher),
            Self::Attachment(_) | Self::Queued(_) | Self::QueuedImage(_) => {}
        }
        hasher.finish()
    }

    fn body(self) -> Body {
        match self {
            Self::Text(text) => {
                let text = text.into_owned();
                Box::new(move || text)
            }
            Self::Attachment(attachment) => {
                let attachment = attachment.clone();
                Box::new(move || body::attachment(&attachment))
            }
            Self::Chip(chip) => {
                let chip = chip.clone();
                Box::new(move || body::chip(&chip))
            }
            Self::Queued(queued) => {
                let text = body::queued(queued);
                Box::new(move || text)
            }
            Self::QueuedImage(image) => {
                let image = image.clone();
                Box::new(move || body::queued_image(&image))
            }
            Self::Sending(since, parts) => Box::new(move || body::sending(since, &parts)),
        }
    }
}

fn queued_part(queue_id: u64) -> String {
    format!("{QUEUED}{queue_id}")
}

fn is_part_of(part: &str, queued: &str) -> bool {
    let rest = part.strip_prefix(queued);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

fn add_queued<'a>(queued: &'a QueuedPrompt, add: &mut impl FnMut(String, Part<'a>)) {
    let name = queued_part(queued.id);
    for (index, image) in queued.images.iter().enumerate() {
        add(format!("{name}:{index}"), Part::QueuedImage(image));
    }
    add(name, Part::Queued(queued));
}

fn add_extras<'a>(
    attachments: impl IntoIterator<Item = &'a ComposerAttachment>,
    chips: impl IntoIterator<Item = &'a ComposerContextChip>,
    add: &mut impl FnMut(String, Part<'a>),
) {
    for attachment in attachments {
        let part = format!("{ATTACHMENT}{}", attachment.id);
        add(part, Part::Attachment(attachment));
    }
    for chip in chips {
        add(format!("{CHIP}{}", chip.id), Part::Chip(chip));
    }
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
        self.save_unsent_work_soon(cx);
        cx.observe_self(|state, cx| state.save_unsent_work_soon(cx))
            .detach();
    }

    pub(crate) fn save_unsent_work_soon(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.async_refresh.unsent.save_scheduled, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let write = this.update(cx, |state, cx| {
                state.async_refresh.unsent.save_scheduled = false;
                state.list_unsent_drafts(cx);
                [
                    state.queue_unsent_changes(),
                    state.right_pane_tabs_to_keep(),
                ]
            });
            let Ok(writes) = write else { return };
            if writes.iter().all(Option::is_none) {
                return;
            }
            cx.background_spawn(
                async move { writes.into_iter().flatten().for_each(|write| write()) },
            )
            .await;
            let _ = this.update(cx, |state, cx| {
                if state.note_not_kept() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn list_unsent_drafts(&mut self, cx: &mut Context<Self>) {
        let chats = (self.composer_drafts.keys())
            .chain(self.restored_drafts.keys())
            .chain(self.composer_attachments.keys())
            .chain(self.composer_context_chips.keys())
            .filter(|chat| !is_unsent_key(chat) && self.holds_unsent_content(chat));
        let drafts = chats.cloned().collect();
        if self.async_refresh.threads.list.drafts_changed(drafts) {
            self.ensure_thread_list(cx);
        }
    }

    pub fn save_unsent_work_now(&mut self) {
        self.queue_unsent_changes();
        self.write_waiting()();
        if let Some(write) = self.right_pane_tabs_to_keep() {
            write();
        }
    }

    fn write_waiting(&self) -> SaveFirst {
        let writer = self.async_refresh.unsent.writer.clone();
        let runtime = self.runtime.clone();
        Box::new(move || writer.write_waiting(runtime.settings()))
    }

    pub(super) fn mark_sending(&mut self, chat_key: &str, queued: Option<QueuedPrompt>) {
        let since = now_millis();
        let sending = Sending { since, queued };
        let sends = &mut self.async_refresh.unsent.sending;
        sends.insert(chat_key.to_owned(), sending);
    }

    pub(super) fn send_when_marked(&mut self, request: SendPromptRequest) {
        let host_id = self.host_id_for_chat(&request.chat_id);
        self.send_when_marked_on_host(host_id, request, None);
    }

    pub(super) fn send_when_marked_on_host(
        &mut self,
        host_id: sage_host_protocol::id::HostId,
        request: SendPromptRequest,
        explicit_intent: Option<sage_acp_protocol::contract::ClientIntentId>,
    ) {
        self.queue_unsent_changes();
        let intent = explicit_intent.or_else(|| {
            self.pending_send_turns.get(&request.chat_id).and_then(|t| {
                sage_acp_protocol::contract::ClientIntentId::parse(&t.client_intent_id).ok()
            })
        });
        self.runtime.send_prompt_for_host_with_intent(
            host_id,
            request,
            intent,
            self.write_waiting(),
        );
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

    pub(super) fn forget_steered_prompt(&mut self, chat_id: &str, queue_id: u64) -> SaveFirst {
        let steered = queued_part(queue_id);
        let unsent = &mut self.async_refresh.unsent;
        let removals = unsent.saved.extract_if(|(chat, part), _| {
            chat == chat_id && (!part.starts_with(QUEUED) || is_part_of(part, &steered))
        });
        let removals = removals.map(|(key, _)| Change { key, body: None });
        lock(&unsent.writer.waiting).extend(removals);
        self.write_waiting()
    }

    pub(super) fn save_queued_again(&mut self, chat_id: &str, queue_id: u64) {
        let edited = queued_part(queue_id);
        for ((chat, part), signature) in &mut self.async_refresh.unsent.saved {
            if chat == chat_id && is_part_of(part, &edited) {
                *signature = UNKNOWN;
            }
        }
    }

    fn forget_ended_sends(&mut self) {
        self.async_refresh
            .unsent
            .sending
            .retain(|chat, _| self.pending_sends.contains_key(chat));
    }

    fn queue_unsent_changes(&mut self) -> Option<SaveFirst> {
        self.note_not_kept();
        self.forget_ended_sends();
        let parts = self.unsent_parts();
        let now: HashMap<_, _> = parts
            .iter()
            .map(|(key, part)| (key.clone(), part.signature()))
            .collect();
        let unsent = &self.async_refresh.unsent;
        let gone = unsent.saved.keys().filter(|key| !now.contains_key(*key));
        let mut changes: Vec<_> = gone
            .map(|key| Change {
                key: key.clone(),
                body: None,
            })
            .collect();
        let has_room = !changes.is_empty();
        let changed = parts.into_iter().filter(|(key, _)| {
            unsent.saved.get(key) != now.get(key) || has_room && unsent.too_large.contains(key)
        });
        changes.extend(changed.map(|(key, part)| Change {
            key,
            body: Some(part.body()),
        }));
        let unsent = &mut self.async_refresh.unsent;
        if has_room {
            unsent.too_large.clear();
        }
        unsent.saved = now;
        let has_changes = !changes.is_empty();
        lock(&unsent.writer.waiting).extend(changes);
        has_changes.then(|| self.write_waiting())
    }

    fn note_not_kept(&mut self) -> bool {
        let unsent = &mut self.async_refresh.unsent;
        let NotKept { too_large, failed } = std::mem::take(&mut *lock(&unsent.writer.not_kept));
        let mut warnings = Vec::new();
        if !failed.is_empty() && unsent.warned.insert(NOT_SAVED.to_owned()) {
            warnings.push(NOT_SAVED);
        }
        for (chat, _) in &too_large {
            if unsent.warned.insert(chat.clone()) {
                warnings.push(TOO_LARGE);
            }
        }
        unsent
            .saved
            .extend(failed.into_iter().map(|key| (key, UNKNOWN)));
        unsent.too_large.extend(too_large);
        for warning in &warnings {
            self.push_toast(*warning, true);
        }
        !warnings.is_empty()
    }

    fn unsent_parts(&self) -> Vec<(Key, Part<'_>)> {
        let sends = &self.async_refresh.unsent.sending;
        let chats: HashSet<&String> = self
            .composer_drafts
            .keys()
            .chain(self.restored_drafts.keys())
            .chain(self.composer_attachments.keys())
            .chain(self.composer_context_chips.keys())
            .chain(self.queued_prompts.keys())
            .chain(sends.keys())
            .collect();
        let mut parts = self.typed_commit_messages();
        let mut sent_ids = HashSet::new();
        for (chat, Sending { since, queued }) in sends {
            let first = parts.len();
            let saved_chat = self.saved_chat(chat);
            let mut add = |part: String, body| parts.push(((saved_chat.clone(), part), body));
            if let Some(queued) = queued {
                add_queued(queued, &mut add);
            } else if let Some(snapshot) = self.pending_sends.get(chat) {
                if !snapshot.raw_draft.is_empty() {
                    let text = snapshot.raw_draft.as_str();
                    add(TEXT.to_owned(), Part::Text(text.into()));
                }
                add_extras(&snapshot.attachments, &snapshot.chips, &mut add);
                sent_ids.extend(snapshot.attachments.iter().map(|sent| &sent.id));
                sent_ids.extend(snapshot.chips.iter().map(|sent| &sent.id));
            }
            let names = parts[first..].iter().map(|((_, part), _)| part.clone());
            let mark = Part::Sending(*since, names.collect());
            parts.push(((saved_chat, SENDING.to_owned()), mark));
        }
        for chat in chats {
            let first = parts.len();
            let saved_chat = self.saved_chat(chat);
            let mut add = |part: String, body| parts.push(((saved_chat.clone(), part), body));
            let sending = sends.get(chat).map(|sending| sending.queued.as_ref());
            let typed = self.typed_text(chat);
            if !typed.is_empty() {
                let is_next = matches!(sending, Some(None));
                let part = if is_next {
                    TEXT_TYPED_DURING_SEND
                } else {
                    TEXT
                };
                add(part.to_owned(), Part::Text(typed));
            }
            let attachments = self.attachments_for(chat).iter();
            let chips = self.context_chips_for(chat).iter();
            add_extras(
                attachments.filter(|unsent| !sent_ids.contains(&unsent.id)),
                chips.filter(|unsent| !sent_ids.contains(&unsent.id)),
                &mut add,
            );
            let sending_id = sending.flatten().map(|queued| queued.id);
            for queued in self.queued_prompts_for(chat) {
                if !queued.steering && Some(queued.id) != sending_id {
                    add_queued(queued, &mut add);
                }
            }
            let target = if chat == NEW_THREAD_KEY {
                Some(self.new_thread_target())
            } else {
                self.unsent_agent(chat)
            };
            if parts.len() > first
                && let Some(target) = target
            {
                parts.push((
                    (saved_chat.clone(), TARGET.to_owned()),
                    Part::Text(target.into()),
                ));
            }
            if parts.len() > first
                && let Some(error) = self.last_send_errors.get(chat)
            {
                let part = (saved_chat.clone(), SEND_ERROR.to_owned());
                parts.push((part, Part::Text(error.into())));
            }
            if parts.len() > first
                && let sage_host_protocol::id::HostId::Remote(iid) = self.host_id_for_chat(chat)
            {
                parts.push((
                    (saved_chat, HOST.to_owned()),
                    Part::Text(iid.to_string().into()),
                ));
            }
        }
        parts
    }

    pub(crate) fn typed_text(&self, chat_key: &str) -> Cow<'_, str> {
        let draft = self.composer_drafts.get(chat_key).map(String::as_str);
        let restored = self.restored_drafts.get(chat_key).map(String::as_str);
        match (restored, draft.filter(|draft| !draft.trim().is_empty())) {
            (Some(restored), Some(draft)) => format!("{restored}\n\n{draft}").into(),
            (text, None) | (None, text) => text.unwrap_or_default().into(),
        }
    }
}

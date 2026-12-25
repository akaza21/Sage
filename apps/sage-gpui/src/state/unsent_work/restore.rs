use std::collections::{HashMap, HashSet};

use sage_acp_store::{chat_exists, turn_started_since};

use super::{
    ATTACHMENT, CHIP, COMMIT_MESSAGE, QUEUED, SENDING, TARGET, TEXT, TEXT_TYPED_DURING_SEND,
    UNKNOWN, body,
};
use crate::state::{DRAFT_CHAT_KEY, NEW_THREAD_KEY, WorkbenchState};

impl WorkbenchState {
    pub(in crate::state) fn restore_unsent_work(&mut self) {
        let rows = match self.runtime.settings().unsent_work() {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(%error, "unsent work could not be read");
                return;
            }
        };
        for row in &rows {
            if let Some(root) = row.part.strip_prefix(COMMIT_MESSAGE)
                && self.projects.iter().any(|it| it.id == row.chat_id)
            {
                let message = row.body.clone().unwrap_or_default();
                let messages = &mut self.async_refresh.unsent.commit_messages;
                messages.insert(root.to_owned(), (row.chat_id.clone(), message));
            }
        }
        let database = self.runtime.database();
        let is_kept = |chat: &str| {
            [DRAFT_CHAT_KEY, NEW_THREAD_KEY]
                .iter()
                .any(|box_key| chat.starts_with(box_key))
                || chat_exists(database, chat).unwrap_or(true)
        };
        let chats: HashSet<_> = rows.iter().map(|row| row.chat_id.as_str()).collect();
        let kept: HashSet<_> = chats.into_iter().filter(|chat| is_kept(chat)).collect();
        let mut sent = HashSet::new();
        for row in rows.iter().filter(|row| row.part == SENDING) {
            let mark = row.body.as_deref().and_then(body::read_sending);
            if let Some((since, parts)) = mark
                && turn_started_since(database, &row.chat_id, since).unwrap_or(true)
            {
                sent.extend(parts.into_iter().map(|part| (row.chat_id.as_str(), part)));
            }
        }
        let mut images: HashMap<_, Vec<_>> = HashMap::new();
        let mut restored = Vec::new();
        for row in &rows {
            let chat = row.chat_id.as_str();
            let body = row.body.as_deref().unwrap_or_default();
            if !kept.contains(chat) || sent.contains(&(chat, row.part.clone())) {
                continue;
            }
            match row
                .part
                .strip_prefix(QUEUED)
                .and_then(|id| id.split_once(':'))
            {
                Some((id, _)) => images
                    .entry((chat, id))
                    .or_default()
                    .extend(body::read_queued_image(body)),
                None => restored.push((chat, row.part.as_str(), body)),
            }
        }
        restored.sort_by_key(|(_, part, _)| {
            let id = part.strip_prefix(QUEUED);
            id.and_then(|id| id.parse::<u64>().ok())
        });
        for (chat, part, body) in restored {
            let id = part.strip_prefix(QUEUED).unwrap_or_default();
            let images = images.remove(&(chat, id)).unwrap_or_default();
            self.restore_unsent_part(chat, part, body, images);
        }
        let keys = rows.into_iter().map(|row| (row.chat_id, row.part));
        self.async_refresh
            .unsent
            .saved
            .extend(keys.map(|key| (key, UNKNOWN)));
    }

    fn restore_unsent_part(
        &mut self,
        chat: &str,
        part: &str,
        body: &str,
        images: Vec<body::RawImage>,
    ) {
        let chat = if chat.starts_with(NEW_THREAD_KEY) {
            NEW_THREAD_KEY
        } else {
            chat
        }
        .to_owned();
        if part == TARGET && chat == NEW_THREAD_KEY {
            self.restore_new_thread_target(body);
        } else if part == TARGET {
            self.restore_unsent_agent(chat, body);
        } else if part == TEXT || part == TEXT_TYPED_DURING_SEND {
            let draft = self.composer_drafts.entry(chat).or_default();
            if !draft.is_empty() {
                draft.push_str("\n\n");
            }
            draft.push_str(body);
        } else if part.starts_with(ATTACHMENT)
            && let Some(mut attachment) = body::read_attachment(body)
        {
            attachment.id = self.next_attachment_id();
            let attachments = self.composer_attachments.entry(chat).or_default();
            attachments.push(attachment);
        } else if part.starts_with(CHIP)
            && let Some(mut chip) = body::read_chip(body)
        {
            chip.id = self.next_context_chip_id();
            let chips = self.composer_context_chips.entry(chat).or_default();
            chips.push(chip);
        } else if part.starts_with(QUEUED)
            && let Some(mut queued) = body::read_queued(body, images)
        {
            queued.id = self.next_queue_id;
            self.next_queue_id += 1;
            self.queued_prompts.entry(chat).or_default().push(queued);
        }
    }
}

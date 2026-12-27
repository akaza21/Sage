use std::collections::{HashMap, HashSet};

use sage_host_protocol::id::{HostId, HostInstanceId};

use super::{
    ATTACHMENT, CHIP, COMMIT_MESSAGE, HOST, QUEUED, SEND_ERROR, TARGET, TEXT,
    TEXT_TYPED_DURING_SEND, UNKNOWN, body,
};
use crate::state::{DRAFT_CHAT_KEY, NEW_THREAD_KEY, WorkbenchState};

fn parse_sending_mark(raw: &str) -> Option<(i64, Vec<String>)> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let since = v["since"].as_i64()?;
    let parts = v["parts"]
        .as_array()?
        .iter()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    Some((since, parts))
}

impl WorkbenchState {
    pub(in crate::state) fn restore_unsent_work(&mut self) {
        let rows = match self.runtime.settings().unsent_work() {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(%error, "unsent work could not be read");
                return;
            }
        };
        let remote_chats: HashSet<String> = rows
            .iter()
            .filter(|r| r.part == HOST && r.body.as_deref().is_some_and(|b| !b.is_empty()))
            .map(|r| r.chat_id.clone())
            .collect();
        let local_rows: Vec<_> = rows
            .into_iter()
            .filter(|r| !remote_chats.contains(&r.chat_id))
            .collect();
        for row in &local_rows {
            if let Some(root) = row.part.strip_prefix(COMMIT_MESSAGE)
                && self.projects.iter().any(|it| it.id == row.chat_id)
            {
                let message = row.body.clone().unwrap_or_default();
                let messages = &mut self.async_refresh.unsent.commit_messages;
                messages.insert(root.to_owned(), (row.chat_id.clone(), message));
            }
        }
        let (kept, sent) = self.runtime.filter_existing_unsent_chats(
            self.active_host_id(),
            &local_rows,
            &[DRAFT_CHAT_KEY, NEW_THREAD_KEY],
        );
        self.apply_restored_rows(self.active_host_id(), &local_rows, &kept, &sent);
        let keys = local_rows.into_iter().map(|row| (row.chat_id, row.part));
        self.async_refresh
            .unsent
            .saved
            .extend(keys.map(|key| (key, UNKNOWN)));
    }

    pub(in crate::state) fn restore_unsent_work_for_host(
        &mut self,
        iid: HostInstanceId,
        bootstrap: &sage_domain::project::BootstrapSnapshot,
    ) {
        if !self.async_refresh.unsent.restored_remote_hosts.insert(iid) {
            return;
        }
        let Ok(rows) = self.runtime.settings().unsent_work() else {
            return;
        };
        let target_host = iid.to_string();
        let host_chats: HashSet<String> = rows
            .iter()
            .filter(|r| r.part == HOST && r.body.as_deref() == Some(target_host.as_str()))
            .map(|r| r.chat_id.clone())
            .collect();
        if host_chats.is_empty() {
            return;
        }
        let host_rows: Vec<_> = rows
            .into_iter()
            .filter(|r| host_chats.contains(&r.chat_id))
            .collect();
        let rail_times: HashMap<&str, i64> = bootstrap
            .projects
            .iter()
            .chain(&bootstrap.unscoped_chats)
            .flat_map(|p| p.rail_chats.iter())
            .map(|c| {
                let latest = c.updated_at.unwrap_or(0).max(c.finished_at.unwrap_or(0));
                (c.id.as_str(), latest)
            })
            .collect();
        let archived_chats: HashSet<&str> = bootstrap
            .projects
            .iter()
            .chain(&bootstrap.unscoped_chats)
            .flat_map(|p| p.rail_archived.iter())
            .map(|c| c.id.as_str())
            .chain(bootstrap.archived_chats.iter().map(|c| c.id.as_str()))
            .collect();
        let mut kept = HashSet::new();
        for cid in &host_chats {
            let already_present = self.composer_drafts.contains_key(cid)
                || self.composer_attachments.contains_key(cid)
                || self.composer_context_chips.contains_key(cid)
                || self.queued_prompts.contains_key(cid)
                || self.async_refresh.unsent.sending.contains_key(cid)
                || self.pending_send_turns.contains_key(cid);
            let exists_on_host = cid.starts_with(DRAFT_CHAT_KEY)
                || cid.starts_with(NEW_THREAD_KEY)
                || rail_times.contains_key(cid.as_str())
                || archived_chats.contains(cid.as_str());
            if !already_present && exists_on_host {
                kept.insert(cid.clone());
            }
        }
        let mut sent = HashSet::new();
        for row in host_rows.iter().filter(|r| r.part == super::SENDING) {
            if let Some(body) = row.body.as_deref()
                && let Some((since, parts)) = parse_sending_mark(body)
                && rail_times
                    .get(row.chat_id.as_str())
                    .is_some_and(|&latest| latest >= since)
            {
                for part in parts {
                    sent.insert((row.chat_id.clone(), part));
                }
            }
        }
        self.apply_restored_rows(HostId::Remote(iid), &host_rows, &kept, &sent);
        // Only track restored rows in `saved`; leave unknown/unseen remote chats untouched
        // so the next save cycle does not delete drafts whose chat was not in the bootstrap list.
        let keys = host_rows
            .into_iter()
            .filter(|row| kept.contains(&row.chat_id))
            .map(|row| (row.chat_id, row.part));
        self.async_refresh
            .unsent
            .saved
            .extend(keys.map(|key| (key, UNKNOWN)));
    }

    fn apply_restored_rows(
        &mut self,
        host_id: HostId,
        rows: &[sage_workbench_store::UnsentWorkRow],
        kept: &HashSet<String>,
        sent: &HashSet<(String, String)>,
    ) {
        let mut images: HashMap<_, Vec<_>> = HashMap::new();
        let mut restored = Vec::new();
        for row in rows {
            if row.part == HOST {
                continue;
            }
            let chat = row.chat_id.as_str();
            let body = row.body.as_deref().unwrap_or_default();
            if !kept.contains(chat) || sent.contains(&(chat.to_owned(), row.part.clone())) {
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
            self.restore_unsent_part(host_id, chat, part, body, images);
        }
    }

    fn restore_unsent_part(
        &mut self,
        host_id: HostId,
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
            self.restore_new_thread_target(host_id, body);
        } else if part == TARGET {
            self.restore_unsent_agent(chat, body);
        } else if part == SEND_ERROR {
            self.keep_send_error(chat, body.to_owned());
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

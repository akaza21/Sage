use std::collections::{HashMap, HashSet};

use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_workbench_store::UnsentWorkRow;

use super::{
    ATTACHMENT, CHIP, COMMIT_MESSAGE, HOST, QUEUED, SEND_ERROR, SENDING, TARGET, TEXT,
    TEXT_TYPED_DURING_SEND, UNKNOWN, WaitingChat, body,
};
use crate::state::{DRAFT_CHAT_KEY, NEW_THREAD_KEY, WorkbenchState, is_unsent_key};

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
        let computers: HashMap<String, HostInstanceId> = rows
            .iter()
            .filter(|row| row.part == HOST)
            .filter_map(|row| {
                let iid = HostInstanceId::parse(row.body.as_deref()?).ok()?;
                Some((row.chat_id.clone(), iid))
            })
            .collect();
        let (remote_rows, local_rows): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .partition(|row| computers.contains_key(&row.chat_id));
        self.restore_typed_for_computers(computers, remote_rows);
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

    fn restore_typed_for_computers(
        &mut self,
        computers: HashMap<String, HostInstanceId>,
        mut rows: Vec<UnsentWorkRow>,
    ) {
        let numbers = rows.iter().flat_map(|row| row.part.split([':', '-']));
        let last_id = numbers.filter_map(|id| id.parse::<u64>().ok()).max();
        let free_id = last_id.map_or(0, |id| id.saturating_add(1));
        self.next_queue_id = self.next_queue_id.max(free_id);
        self.next_attach_id = self.next_attach_id.max(free_id);
        self.next_chip_id = self.next_chip_id.max(free_id);
        let in_doubt: HashSet<(String, String)> = rows
            .iter()
            .filter(|row| row.part == SENDING)
            .filter_map(|row| Some((row, parse_sending_mark(row.body.as_deref()?)?.1)))
            .flat_map(|(row, parts)| parts.into_iter().map(|part| (row.chat_id.clone(), part)))
            .collect();
        for (chat, iid) in computers {
            let is_unsent = is_unsent_key(&chat);
            let (typed, later): (Vec<_>, _) = rows.into_iter().partition(|row| {
                let key = (row.chat_id.clone(), row.part.clone());
                let is_text = matches!(&*row.part, TEXT | TEXT_TYPED_DURING_SEND | SEND_ERROR);
                let is_extra = row.part.starts_with(ATTACHMENT) || row.part.starts_with(CHIP);
                row.chat_id == chat
                    && (is_unsent || !chat.starts_with(NEW_THREAD_KEY))
                    && (is_text || is_extra || is_unsent && matches!(&*row.part, TARGET | HOST))
                    && !in_doubt.contains(&key)
            });
            rows = later;
            let kept = HashSet::from([chat.clone()]);
            self.apply_restored_rows(HostId::Remote(iid), &typed, &kept, &HashSet::new());
            let unsent = &mut self.async_refresh.unsent;
            for row in typed {
                let key = (row.chat_id, row.part);
                unsent.read_at_start.insert(key.clone());
                unsent.saved.insert(key, UNKNOWN);
            }
            if !is_unsent {
                let is_text_in_doubt = in_doubt.contains(&(chat.clone(), TEXT.to_owned()));
                let waiting = WaitingChat {
                    iid,
                    is_text_in_doubt,
                };
                unsent.waiting_for_computer.insert(chat, waiting);
            }
        }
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
        let unsent = &self.async_refresh.unsent;
        let host_rows: Vec<_> = rows
            .into_iter()
            .filter(|row| {
                let key = (row.chat_id.clone(), row.part.clone());
                host_chats.contains(&row.chat_id)
                    && (row.part == HOST
                        || !unsent.read_at_start.contains(&key) && !unsent.saved.contains_key(&key))
            })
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
            let exists_on_host = cid.starts_with(DRAFT_CHAT_KEY)
                || cid.starts_with(NEW_THREAD_KEY)
                || rail_times.contains_key(cid.as_str())
                || archived_chats.contains(cid.as_str());
            if exists_on_host {
                kept.insert(cid.clone());
            }
        }
        let mut sent = HashSet::new();
        for row in host_rows.iter().filter(|r| r.part == SENDING) {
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
        let unsent = &mut self.async_refresh.unsent;
        (unsent.waiting_for_computer).retain(|chat, _| !kept.contains(chat));
        let keys = host_rows
            .into_iter()
            .filter(|row| kept.contains(&row.chat_id))
            .map(|row| (row.chat_id, row.part));
        unsent.saved.extend(keys.map(|key| (key, UNKNOWN)));
    }

    fn apply_restored_rows(
        &mut self,
        host_id: HostId,
        rows: &[UnsentWorkRow],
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

use sage_core::limits::prompt_files::{FILE_COUNT, TOTAL_BYTES};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

pub(crate) mod attachment;
pub(crate) mod draft;
pub(crate) mod limits;
pub(crate) mod picked_images;
pub(crate) mod read;
pub(crate) use read::file_is_excluded;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod tests;

pub const PASTED_TEXT_NAME: &str = "pasted-text.txt";
const OWNER_COUNT: usize = 16;
const STORE_BYTES: usize = 1024 * 1024;
pub use attachment::{attachment, release_detached, retry_origin};

pub(crate) use sage_acp_core::{Resource, Resources};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFiles {
    pub revision: String,
    pub files: Vec<FileSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSummary {
    pub id: String,
    pub name: String,
    pub bytes: usize,
}
struct Batch {
    revision: String,
    attached_at: i64,
    resources: Resources,
}
struct Sent {
    attached_at: i64,
    client_intent_id: String,
    resources: Option<Resources>,
    sequence: u64,
}
pub struct RetryOrigin {
    pub client_intent_id: String,
    pub attachments: Option<usize>,
}
pub enum Selection {
    None,
    Revision(String),
    Retry(RetryOrigin),
}
#[derive(Default)]
pub struct FileStages {
    batches: BTreeMap<(String, String), Batch>,
    sent: BTreeMap<(String, String), Sent>,
    sequence: u64,
    handed: Option<draft::Handed>,
}
impl FileStages {
    pub fn stage(
        &mut self,
        project: &str,
        chat: &str,
        attached_at: i64,
        expected: Option<&str>,
        resources: Resources,
    ) -> Result<StagedFiles, &'static str> {
        let key = (project.to_owned(), chat.to_owned());
        if draft::is_draft(project) {
            self.release_other_drafts(chat);
        }
        if self
            .batches
            .get(&key)
            .is_some_and(|b| b.attached_at != attached_at)
        {
            self.batches.remove(&key);
        }
        let current = self.batches.get(&key);
        if current.map(|b| b.revision.as_str()) != expected {
            return Err("Attachments changed; reload the staged attachments before retrying.");
        }
        if current.is_none() && self.batches.len() >= OWNER_COUNT {
            return Err("Too many chats have staged attachments.");
        }
        while self.retained(Some(&key)) + resources.retained_bytes() > STORE_BYTES {
            if !self.release_oldest_sent(None) {
                return Err(
                    "Staged attachment memory limit reached; remove other attachments first.",
                );
            }
        }
        let batch = Batch {
            revision: uuid::Uuid::new_v4().to_string(),
            attached_at,
            resources,
        };
        let summary = summary(&batch);
        self.batches.insert(key, batch);
        Ok(summary)
    }
    fn retained(&self, except: Option<&(String, String)>) -> usize {
        let staged = self.batches.iter().filter(|(k, _)| Some(*k) != except);
        let sent = self.sent.values().filter_map(|s| s.resources.as_ref());
        staged
            .map(|(_, b)| b.resources.retained_bytes())
            .sum::<usize>()
            + sent.map(Resources::retained_bytes).sum::<usize>()
    }
    fn release_oldest_sent(&mut self, keep: Option<&(String, String)>) -> bool {
        let oldest = self
            .sent
            .iter_mut()
            .filter(|(k, s)| {
                Some(*k) != keep && s.resources.as_ref().is_some_and(|r| !r.0.is_empty())
            })
            .min_by_key(|(_, s)| s.sequence);
        oldest.map(|(_, s)| s.resources = None).is_some()
    }
    pub fn append_text(
        &mut self,
        project: &str,
        chat: &str,
        attached_at: i64,
        expected: Option<&str>,
        text: String,
    ) -> Result<StagedFiles, &'static str> {
        if text.is_empty() {
            return Err("Pasted text is empty.");
        }
        if text.len() > TOTAL_BYTES {
            return Err(limits::PASTE_OVER_TOTAL.as_str());
        }
        let current = self
            .batches
            .get(&(project.to_owned(), chat.to_owned()))
            .filter(|b| b.attached_at == attached_at)
            .map(|b| b.resources.0.as_slice())
            .unwrap_or_default();
        if current.len() >= FILE_COUNT {
            return Err(limits::OVER_COUNT.as_str());
        }
        if current.iter().map(|r| r.bytes.len()).sum::<usize>() + text.len() > TOTAL_BYTES {
            return Err(limits::OVER_TOTAL.as_str());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut next = Vec::with_capacity(current.len() + 1);
        next.extend_from_slice(current);
        next.push(Resource {
            id: id.clone(),
            name: PASTED_TEXT_NAME.to_owned(),
            bytes: text.into_bytes(),
        });
        let mut staged = self.stage(
            project,
            chat,
            attached_at,
            expected,
            Resources(Arc::new(next)),
        )?;
        staged.added = Some(id);
        Ok(staged)
    }
    pub fn selected(
        &self,
        project: &str,
        chat: &str,
        selection: &Selection,
    ) -> Result<Resources, &'static str> {
        let key = (project.to_owned(), chat.to_owned());
        match selection {
            Selection::None => Ok(Resources::default()),
            Selection::Revision(revision) => self
                .batches
                .get(&key)
                .filter(|b| b.revision == *revision)
                .map(|b| b.resources.clone())
                .ok_or("Attachments changed; review them and send again."),
            Selection::Retry(origin) => match self.sent.get(&key) {
                Some(sent) if sent.client_intent_id == origin.client_intent_id => sent
                    .resources
                    .clone()
                    .ok_or("The attachments sent with that message were released; attach them again and send a new message."),
                _ => match origin.attachments {
                    Some(0) => Ok(Resources::default()),
                    Some(_) => Err(
                        "The attachments sent with that message are no longer held. Attach them again and send a new message.",
                    ),
                    None => Err(
                        "That message's record does not show whether it carried attachments, so it cannot be retried. Send it again as a new message.",
                    ),
                },
            },
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_handed_for_test(&self) -> bool {
        self.handed.is_some()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn get(&self, project: &str, chat: &str) -> Resources {
        self.batches
            .get(&(project.to_owned(), chat.to_owned()))
            .map(|b| b.resources.clone())
            .unwrap_or_default()
    }
    pub fn list(&self, project: &str, chat: &str) -> Option<StagedFiles> {
        self.batches
            .get(&(project.to_owned(), chat.to_owned()))
            .map(summary)
    }
    pub fn remove(
        &mut self,
        project: &str,
        chat: &str,
        revision: &str,
        id: &str,
    ) -> Result<Option<StagedFiles>, &'static str> {
        let key = (project.to_owned(), chat.to_owned());
        let batch = self
            .batches
            .get_mut(&key)
            .ok_or("No attachments are staged for this chat.")?;
        if batch.revision != revision {
            return Err("Attachments changed; reload before removing.");
        }
        if !batch.resources.0.iter().any(|r| r.id == id) {
            return Err("Attachment does not belong to this chat.");
        }
        Arc::make_mut(&mut batch.resources.0).retain(|r| r.id != id);
        if batch.resources.0.is_empty() {
            self.batches.remove(&key);
            return Ok(None);
        }
        batch.revision = uuid::Uuid::new_v4().to_string();
        Ok(Some(summary(batch)))
    }
    pub fn unstage_sent(&mut self, project: &str, chat: &str, sent: &Resources) {
        self.forget_handoff(project, chat);
        let key = (project.to_owned(), chat.to_owned());
        if self
            .batches
            .get(&key)
            .is_some_and(|b| !sent.0.is_empty() && Arc::ptr_eq(&b.resources.0, &sent.0))
        {
            self.batches.remove(&key);
        }
    }
    pub fn consume(
        &mut self,
        project: &str,
        chat: &str,
        attached_at: i64,
        client_intent_id: &str,
        sent: &Resources,
    ) {
        self.unstage_sent(project, chat, sent);
        let key = (project.to_owned(), chat.to_owned());
        self.sequence += 1;
        self.sent.insert(
            key.clone(),
            Sent {
                attached_at,
                client_intent_id: client_intent_id.to_owned(),
                resources: Some(sent.clone()),
                sequence: self.sequence,
            },
        );
        self.bound_sent(&key);
    }
    fn bound_sent(&mut self, keep: &(String, String)) {
        const MAX_SENT_ENTRIES: usize = 64;
        loop {
            let held = self
                .sent
                .values()
                .filter_map(|s| s.resources.as_ref())
                .filter(|r| !r.0.is_empty());
            let count = held.clone().count();
            if count <= OWNER_COUNT && self.retained(None) <= STORE_BYTES {
                break;
            }
            if !self.release_oldest_sent(Some(keep)) {
                break;
            }
        }
        while self.sent.len() > MAX_SENT_ENTRIES {
            let oldest = self
                .sent
                .iter()
                .filter(|(k, s)| *k != keep && s.resources.is_none())
                .min_by_key(|(_, s)| s.sequence)
                .map(|(k, _)| k.clone());
            let Some(oldest) = oldest else {
                break;
            };
            self.sent.remove(&oldest);
        }
    }
    pub fn clear_chat(&mut self, project: &str, chat: &str) {
        self.forget_handoff(project, chat);
        let key = (project.to_owned(), chat.to_owned());
        self.batches.remove(&key);
        self.sent.remove(&key);
    }
    pub fn clear(&mut self) {
        self.handed = None;
        self.batches.clear();
        self.sent.clear();
    }
    fn owners(&self) -> Vec<(String, String, i64)> {
        let sent = self.sent.iter().map(|(k, s)| (k, s.attached_at));
        self.batches
            .iter()
            .filter(|((project, _), _)| !draft::is_draft(project))
            .map(|(k, batch)| (k, batch.attached_at))
            .chain(sent)
            .map(|((project, chat), attached_at)| (project.clone(), chat.clone(), attached_at))
            .collect()
    }
}

fn summary(batch: &Batch) -> StagedFiles {
    StagedFiles {
        added: None,
        revision: batch.revision.clone(),
        files: batch
            .resources
            .0
            .iter()
            .map(|r| FileSummary {
                id: r.id.clone(),
                name: r.name.clone(),
                bytes: r.bytes.len(),
            })
            .collect(),
    }
}

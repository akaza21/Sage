use super::{Batch, FileStages, StagedFiles, summary};
pub(crate) use crate::error::PromptDraftError;
use serde::Deserialize;

const DRAFT_PROJECT: &str = "";
const DRAFT_ATTACHMENT: i64 = 0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftOwner {
    draft_token: String,
}

impl DraftOwner {
    pub fn key(&self) -> Result<(String, String, i64), PromptDraftError> {
        uuid::Uuid::parse_str(&self.draft_token)
            .map(|token| {
                (
                    DRAFT_PROJECT.to_owned(),
                    token.hyphenated().to_string(),
                    DRAFT_ATTACHMENT,
                )
            })
            .map_err(|_| PromptDraftError::InvalidDraft)
    }
}

pub(super) fn is_draft(project: &str) -> bool {
    project == DRAFT_PROJECT
}

pub(super) struct Handed {
    chat: (String, String),
    token: String,
    revision: String,
}

impl FileStages {
    pub(super) fn release_other_drafts(&mut self, keep: &str) {
        self.batches
            .retain(|(project, token), _| !is_draft(project) || token == keep);
        if self.handed.as_ref().is_some_and(|h| h.token != keep) {
            self.handed = None;
        }
    }

    pub fn release_draft(&mut self, project: &str, token: &str) {
        if is_draft(project) {
            self.batches.remove(&(project.to_owned(), token.to_owned()));
            if self.handed.as_ref().is_some_and(|h| h.token == token) {
                self.handed = None;
            }
        }
    }

    pub(super) fn forget_handoff(&mut self, project: &str, chat: &str) {
        if self
            .handed
            .as_ref()
            .is_some_and(|h| h.chat.0 == project && h.chat.1 == chat)
        {
            self.handed = None;
        }
    }

    pub fn clear_chats(&mut self) {
        if let Some(handed) = self.handed.take() {
            let Handed { chat, token, .. } = handed;
            if let Some(batch) = self.batches.remove(&chat) {
                self.release_other_drafts(&token);
                let back = Batch {
                    revision: uuid::Uuid::new_v4().to_string(),
                    attached_at: DRAFT_ATTACHMENT,
                    resources: batch.resources,
                };
                self.batches.insert((DRAFT_PROJECT.to_owned(), token), back);
            }
        }
        self.batches.retain(|(project, _), _| is_draft(project));
        self.sent.clear();
    }

    pub fn hand_off(
        &mut self,
        from: (&str, &str),
        to: (&str, &str, i64),
        revision: &str,
    ) -> Result<StagedFiles, &'static str> {
        let source = (from.0.to_owned(), from.1.to_owned());
        let target = (to.0.to_owned(), to.1.to_owned());
        let admitted = match (is_draft(from.0), is_draft(to.0)) {
            (true, false) => true,
            (false, true) => self
                .handed
                .as_ref()
                .is_some_and(|h| h.chat == source && h.token == to.1 && h.revision == revision),
            _ => false,
        };
        if !admitted {
            return Err("Attachments move only from a draft to its chat, and back.");
        }
        if self
            .batches
            .get(&source)
            .is_none_or(|batch| batch.revision != revision)
        {
            return Err("Attachments changed; review them and send again.");
        }
        if self.batches.contains_key(&target) {
            return Err("That chat already has staged attachments.");
        }
        let resources = self
            .batches
            .remove(&source)
            .expect("checked above")
            .resources;
        if is_draft(to.0) {
            self.release_other_drafts(to.1);
        }
        let batch = Batch {
            revision: uuid::Uuid::new_v4().to_string(),
            attached_at: to.2,
            resources,
        };
        let moved = summary(&batch);
        self.handed = (!is_draft(to.0)).then(|| Handed {
            chat: target.clone(),
            token: from.1.to_owned(),
            revision: batch.revision.clone(),
        });
        self.batches.insert(target, batch);
        Ok(moved)
    }
}

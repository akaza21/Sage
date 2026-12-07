use std::collections::HashMap;

use sage_core::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};

use crate::attached_context::{AttachedContext, AttachedContexts};
use sage_db::database::Database;
use sage_workbench_store::chat_queue::{
    load_project_queued_prompts_store, replace_chat_queued_prompts_store,
    verify_queued_image_identity,
};
use sage_workbench_store::image_artifacts::verify_image_reference;

const MAX_PROMPTS: usize = 8;
const MAX_PROMPT_BYTES: usize = 16 * 1024;
const MAX_QUEUE_BYTES: usize = 512 * 1024;
const MAX_ID_BYTES: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DurableQueuedPrompt {
    pub id: String,
    pub text: String,
    pub attached_context: AttachedContexts,
    pub binding_id: String,
    pub model_id: Option<String>,
    pub status: QueuedPromptStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueuedPromptStatus {
    Queued,
    Sending,
    Blocked,
    OutcomeUnknown,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.contains('\0')
}

fn admitted_prompts(prompts: &[DurableQueuedPrompt]) -> AppResult<String> {
    if prompts.len() > MAX_PROMPTS {
        return Err(AppError::ResourceLimit(
            "Chat prompt queue exceeds eight items".into(),
        ));
    }
    let mut ids = std::collections::HashSet::new();
    for prompt in prompts {
        if !valid_id(&prompt.id)
            || !valid_id(&prompt.binding_id)
            || prompt
                .model_id
                .as_deref()
                .is_some_and(|value| !valid_id(value))
            || (prompt.text.trim().is_empty() && prompt.attached_context.as_slice().is_empty())
            || prompt.text.len() > MAX_PROMPT_BYTES
            || !ids.insert(prompt.id.as_str())
        {
            return Err(AppError::InvalidRequest(
                "Queued Chat prompt is invalid".into(),
            ));
        }
    }
    let json = serde_json::to_string(prompts)
        .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
    if json.len() > MAX_QUEUE_BYTES {
        return Err(AppError::ResourceLimit(
            "Chat prompt queue exceeds 512 KiB".into(),
        ));
    }
    Ok(json)
}

pub trait ChatQueueStore {
    fn replace_chat_queued_prompts(
        &self,
        project_id: &str,
        chat_id: &str,
        prompts: &[DurableQueuedPrompt],
    ) -> AppResult<()>;

    fn project_chat_queued_prompts(
        &self,
        project_id: &str,
    ) -> AppResult<HashMap<String, Vec<DurableQueuedPrompt>>>;
}

impl ChatQueueStore for Database {
    fn replace_chat_queued_prompts(
        &self,
        project_id: &str,
        chat_id: &str,
        prompts: &[DurableQueuedPrompt],
    ) -> AppResult<()> {
        if !valid_id(project_id) || !valid_id(chat_id) {
            return Err(AppError::InvalidRequest(
                "Queued Chat owner is invalid".into(),
            ));
        }
        let json = admitted_prompts(prompts)?;
        let mut images = HashMap::new();
        for prompt in prompts {
            for context in prompt.attached_context.as_slice() {
                if let AttachedContext::Image(image) = context
                    && images
                        .insert(image.artifact_id.clone(), (prompt.id.as_str(), image))
                        .is_some()
                {
                    return Err(AppError::InvalidRequest(
                        "Image artifact occurs in multiple queued prompts".into(),
                    ));
                }
            }
        }
        replace_chat_queued_prompts_store(
            self,
            project_id,
            chat_id,
            (!prompts.is_empty()).then_some(json.as_str()),
            &images,
            |stored| {
                for prompt in prompts {
                    let unchanged = stored.get(&prompt.id).is_some_and(|before| {
                        serde_json::to_value(prompt).is_ok_and(|now| &now == before)
                    });
                    if !unchanged {
                        crate::attached_context::admit_browser_elements(&prompt.attached_context)
                            .map_err(|refusal| AppError::InvalidRequest(refusal.message().into()))?;
                    }
                }
                Ok(())
            },
        )
    }

    fn project_chat_queued_prompts(
        &self,
        project_id: &str,
    ) -> AppResult<HashMap<String, Vec<DurableQueuedPrompt>>> {
        if !valid_id(project_id) {
            return Err(AppError::InvalidRequest(
                "Queued Chat Project is invalid".into(),
            ));
        }
        load_project_queued_prompts_store(
            self,
            project_id,
            |connection, chat_id, json, expected_images| {
                if json.len() > MAX_QUEUE_BYTES {
                    return Err(AppError::ResourceLimit(
                        "Chat prompt queue exceeds 512 KiB".into(),
                    ));
                }
                let mut prompts: Vec<DurableQueuedPrompt> = serde_json::from_str(json)
                    .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
                admitted_prompts(&prompts)?;
                for prompt in &prompts {
                    for context in prompt.attached_context.as_slice() {
                        if let AttachedContext::Image(image) = context {
                            if !expected_images.insert(image.artifact_id.clone()) {
                                return Err(AppError::InvalidRequest(
                                    "Queued image artifact is duplicated".into(),
                                ));
                            }
                            verify_image_reference(
                                connection,
                                self.image_artifact_root()?,
                                project_id,
                                chat_id,
                                image,
                            )?;
                            verify_queued_image_identity(
                                connection,
                                &image.artifact_id,
                                &prompt.id,
                            )?;
                        }
                    }
                }
                for prompt in &mut prompts {
                    if !matches!(prompt.status, QueuedPromptStatus::OutcomeUnknown) {
                        prompt.status = QueuedPromptStatus::Blocked;
                    }
                }
                Ok(prompts)
            },
        )
    }
}

#[cfg(test)]
#[path = "chat_queue_tests.rs"]
mod tests;

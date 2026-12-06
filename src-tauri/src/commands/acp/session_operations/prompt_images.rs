use std::sync::Arc;

use crate::state::AppState;
use sage_acp_core::prompt_images::{
    ImagePreview, ImageRefusal, PromptImage, PromptImages, admit_sizes,
};
use sage_acp_protocol::{
    contract::{SageAgentSessionId, SageChatId, SageProjectId},
    intent::ImageMediaType,
};
use sage_acp_service::{
    attached_context::{AttachedContext, AttachedContexts},
    ipc::{AcpIpcError, AcpUnavailableReason},
    transcript_quote::Prompt,
};

use super::super::errors::{internal_error, safe_message, store_error};
use sage_core::limits::{
    ECHOED_PROMPT_IMAGE_TOTAL_BYTES, IMAGE_PREVIEW_BYTES, PROMPT_IMAGE_COUNT,
    PROMPT_IMAGE_TOTAL_BYTES,
};
use sage_images::attachment::ImageAttachedContext;

fn requested(contexts: &AttachedContexts) -> Vec<&ImageAttachedContext> {
    contexts
        .as_slice()
        .iter()
        .filter_map(|context| match context {
            AttachedContext::Image(image) => Some(image),
            _ => None,
        })
        .collect()
}

fn unsupported() -> AcpIpcError {
    AcpIpcError::Unavailable {
        reason: AcpUnavailableReason::ImageInputUnsupported,
        message: text(ImageRefusal::Unsupported.message()),
    }
}

pub(super) fn admit_elements(contexts: &AttachedContexts) -> Result<(), AcpIpcError> {
    sage_acp_service::attached_context::admit_browser_elements(contexts).map_err(|refusal| {
        AcpIpcError::InvalidRequest {
            message: safe_message(refusal.message()),
        }
    })
}

pub(super) fn image_input_block(contexts: &AttachedContexts) -> Result<(), AcpIpcError> {
    if !requested(contexts).is_empty() {
        return Err(unsupported());
    }
    admit_elements(contexts)
}

pub(super) async fn attach(
    state: &AppState,
    prompt: &mut Prompt,
    contexts: &AttachedContexts,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    session_id: &SageAgentSessionId,
) -> Result<Vec<String>, AcpIpcError> {
    let images = requested(contexts);
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let page = state
        .acp
        .load_chat_page(project_id.clone(), chat_id.clone(), None)
        .map_err(store_error)?;
    let Some(session) = page
        .sessions
        .as_slice()
        .iter()
        .find(|session| &session.id == session_id && session.capabilities.prompt_images)
    else {
        return Err(unsupported());
    };
    let (bounds, total_bytes) = prompt_bounds(session.binding_id.as_str());
    if images.len() > PROMPT_IMAGE_COUNT {
        return Err(refused(ImageRefusal::TooMany));
    }
    let stored = load(
        &state.database,
        project_id.as_str(),
        chat_id.as_str(),
        &images,
    )?;
    let permit = sage_images::image_work_permit().await;
    let normalized = tauri::async_runtime::spawn_blocking(move || normalize(stored, bounds))
        .await
        .map_err(|_| internal_error())??;
    drop(permit);
    admit_sizes(
        normalized.iter().map(|image| image.bytes.len()),
        total_bytes,
    )
    .map_err(refused)?;
    prompt.images = PromptImages(Arc::new(normalized));
    Ok(images
        .iter()
        .map(|image| image.artifact_id.clone())
        .collect())
}

fn prompt_bounds(binding_id: &str) -> (sage_images::Bounds, usize) {
    use sage_binding_codex::CODEX_BINDING_ID;
    use sage_binding_pi::native_admission::PI_BINDING_ID;
    if matches!(binding_id, CODEX_BINDING_ID | PI_BINDING_ID) {
        (
            sage_images::ECHOED_PROMPT_IMAGE_BOUNDS,
            ECHOED_PROMPT_IMAGE_TOTAL_BYTES,
        )
    } else {
        (sage_images::PROMPT_IMAGE_BOUNDS, PROMPT_IMAGE_TOTAL_BYTES)
    }
}

fn text(message: String) -> sage_acp_protocol::contract::SafeText<8192> {
    sage_acp_protocol::contract::SafeText::new("message", message)
        .unwrap_or_else(|_| safe_message("The attached images cannot be sent."))
}

fn refused(refusal: ImageRefusal) -> AcpIpcError {
    AcpIpcError::InvalidRequest {
        message: text(refusal.message()),
    }
}

fn gone() -> AcpIpcError {
    AcpIpcError::InvalidRequest {
        message: safe_message(
            "An attached image is no longer available. Remove it and attach it again.",
        ),
    }
}

fn load(
    database: &sage_db::database::Database,
    project_id: &str,
    chat_id: &str,
    images: &[&ImageAttachedContext],
) -> Result<Vec<(ImageMediaType, Vec<u8>)>, AcpIpcError> {
    let root = database.image_artifact_root().map_err(|_| gone())?;
    let connection = database.connection();
    images
        .iter()
        .map(|image| {
            sage_images::verify_image_reference(&connection, root, project_id, chat_id, image)
                .map(|bytes| (image.media_type, bytes))
                .map_err(|_| gone())
        })
        .collect()
}

fn normalize(
    stored: Vec<(ImageMediaType, Vec<u8>)>,
    bounds: sage_images::Bounds,
) -> Result<Vec<PromptImage>, AcpIpcError> {
    stored
        .into_iter()
        .map(|(media_type, bytes)| {
            let normalized =
                sage_images::normalize_image(media_type, &bytes, bounds).map_err(|error| {
                    match error {
                        sage_core::error::AppError::ResourceLimit(_) => {
                            refused(ImageRefusal::TooLarge(bounds.bytes))
                        }
                        sage_core::error::AppError::InvalidRequest(message) => {
                            AcpIpcError::InvalidRequest {
                                message: text(format!(
                                    "An attached image cannot be sent: {message}."
                                )),
                            }
                        }
                        _ => gone(),
                    }
                })?;
            drop(bytes);
            let preview = if normalized.bytes.len() <= IMAGE_PREVIEW_BYTES {
                ImagePreview::Full
            } else {
                match sage_images::normalize_image(
                    normalized.media_type,
                    &normalized.bytes,
                    sage_images::PREVIEW_IMAGE_BOUNDS,
                ) {
                    Ok(small) => ImagePreview::Thumbnail(small.media_type, small.bytes),
                    Err(_) => ImagePreview::Unavailable,
                }
            };
            Ok(PromptImage {
                media_type: normalized.media_type,
                bytes: normalized.bytes,
                preview,
            })
        })
        .collect()
}

#[cfg(test)]
fn read(
    database: &sage_db::database::Database,
    project_id: &str,
    chat_id: &str,
    images: &[&ImageAttachedContext],
) -> Result<Vec<PromptImage>, AcpIpcError> {
    normalize(
        load(database, project_id, chat_id, images)?,
        sage_images::PROMPT_IMAGE_BOUNDS,
    )
}

pub(super) fn retire(
    state: &AppState,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    artifact_ids: &[String],
) {
    if artifact_ids.is_empty() {
        return;
    }
    let Ok(root) = state.database.image_artifact_root() else {
        return;
    };
    let ids: Vec<&str> = artifact_ids.iter().map(String::as_str).collect();
    let _ = sage_images::retire_sent_images(
        &state.database.connection(),
        root,
        project_id.as_str(),
        chat_id.as_str(),
        &ids,
    );
}

#[cfg(test)]
#[path = "prompt_images_tests.rs"]
mod tests;

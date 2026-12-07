use base64::{Engine as _, engine::general_purpose::STANDARD};
use sage_core::error::{AppError, AppResult};
use sage_core::limits::IMAGE_OWNER_ID_BYTES;
use serde::Deserialize;
use tauri::State;

use crate::state::AppState;
use sage_acp_protocol::intent::ImageMediaType;
use sage_acp_service::service::prompt_files::picked_images::{
    PreparedImage, prepare_image, store_image,
};
use sage_db::database::Database;
use sage_images::attachment::ImageAttachedContext;
use sage_workbench_store::image_artifacts::{read_image_thumbnail, remove_pending_image};
use sage_workbench_store::project_registry::ProjectRegistryStore;

const MAX_IMAGE_BASE64_BYTES: usize = sage_core::limits::IMAGE_UPLOAD_BYTES.div_ceil(3) * 4;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UploadChatImageRequest {
    pub(crate) project_id: String,
    pub(crate) project_generation: u64,
    pub(crate) chat_id: String,
    pub(crate) media_type: ImageMediaType,
    pub(crate) data_base64: String,
    pub(crate) label: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemoveChatImageRequest {
    project_id: String,
    project_generation: u64,
    chat_id: String,
    artifact_id: String,
}

#[tauri::command]
pub(crate) async fn upload_chat_image(
    state: State<'_, AppState>,
    request: UploadChatImageRequest,
) -> Result<ImageAttachedContext, String> {
    upload_chat_image_inner(&state, request).await
}

pub(crate) async fn upload_chat_image_inner(
    state: &AppState,
    request: UploadChatImageRequest,
) -> Result<ImageAttachedContext, String> {
    let generation = request.project_generation;
    let stale = || "Project changed before image upload".to_owned();
    if generation != *state.project_transitions.lock().await {
        return Err(stale());
    }
    let permit = sage_images::image_work_permit().await;
    let prepared = tauri::async_runtime::spawn_blocking(move || prepare_upload(request))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    drop(permit);
    let transition = state.project_transitions.lock().await;
    if generation != *transition {
        return Err(stale());
    }
    let database = state.database.clone();
    let stored = tauri::async_runtime::spawn_blocking(move || store_upload(&database, prepared))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string());
    drop(transition);
    stored
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadChatImageThumbnailRequest {
    project_id: String,
    chat_id: String,
    artifact_id: String,
}

#[tauri::command]
pub(crate) async fn read_chat_image_thumbnail(
    state: State<'_, AppState>,
    request: ReadChatImageThumbnailRequest,
) -> Result<tauri::ipc::Response, String> {
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if database.active_project_id()?.as_deref() != Some(request.project_id.as_str()) {
            return Err(AppError::InvalidRequest(
                "image project is not active".into(),
            ));
        }
        read_image_thumbnail(
            &database.connection(),
            database.image_artifact_root()?,
            &request.project_id,
            &request.chat_id,
            &request.artifact_id,
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map(tauri::ipc::Response::new)
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn remove_chat_image(
    state: State<'_, AppState>,
    request: RemoveChatImageRequest,
) -> Result<(), String> {
    let transition = state.project_transitions.lock().await;
    if request.project_generation != *transition {
        return Err("Project changed before image removal".into());
    }
    let database = state.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if database.active_project_id()?.as_deref() != Some(request.project_id.as_str()) {
            return Err(AppError::InvalidRequest(
                "image project is not active".into(),
            ));
        }
        let connection = database.write_connection()?;
        remove_pending_image(
            &connection,
            database.image_artifact_root()?,
            &request.project_id,
            &request.chat_id,
            &request.artifact_id,
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

pub(crate) struct PreparedUpload {
    project_id: String,
    chat_id: String,
    image: PreparedImage,
}

#[cfg(test)]
pub(crate) fn upload_image_payload(
    database: &Database,
    request: UploadChatImageRequest,
) -> AppResult<ImageAttachedContext> {
    store_upload(database, prepare_upload(request)?)
}

pub(crate) fn prepare_upload(mut request: UploadChatImageRequest) -> AppResult<PreparedUpload> {
    if request.data_base64.is_empty() || request.data_base64.len() > MAX_IMAGE_BASE64_BYTES {
        return Err(AppError::ResourceLimit(
            "image upload exceeds its bound".into(),
        ));
    }
    if request.project_id.is_empty()
        || request.project_id.len() > IMAGE_OWNER_ID_BYTES
        || request.chat_id.is_empty()
        || request.chat_id.len() > IMAGE_OWNER_ID_BYTES
    {
        return Err(AppError::InvalidRequest("image owner is invalid".into()));
    }
    let encoded = std::mem::take(&mut request.data_base64);
    let bytes = STANDARD
        .decode(&encoded)
        .map_err(|_| AppError::InvalidRequest("image data is not valid base64".into()))?;
    drop(encoded);
    Ok(PreparedUpload {
        project_id: request.project_id,
        chat_id: request.chat_id,
        image: prepare_image(request.media_type, bytes, request.label)?,
    })
}

pub(crate) fn store_upload(
    database: &Database,
    upload: PreparedUpload,
) -> AppResult<ImageAttachedContext> {
    store_image(database, &upload.project_id, &upload.chat_id, &upload.image)
}

#[cfg(test)]
mod tests;

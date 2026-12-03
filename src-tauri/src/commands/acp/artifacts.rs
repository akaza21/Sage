use rusqlite::OptionalExtension;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_core::time::now_millis;
use sage_db::artifacts::{CreateAnnotationInput, UpdateArtifactInput};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    acp::{
        artifacts::{
            ARTIFACT_UPDATED_EVENT, ArtifactAnnotationDto, ArtifactRecordDto, ArtifactSummaryDto,
            ArtifactUpdatedEventV1,
        },
        ipc::{AcpCapacityResource, AcpIpcError},
    },
    state::AppState,
};

use super::{internal_error, safe_message};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ListChatArtifactsRequest {
    project_id: SageProjectId,
    chat_id: SageChatId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReadChatArtifactRequest {
    project_id: SageProjectId,
    chat_id: SageChatId,
    artifact_id: String,
    #[serde(default)]
    version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UpdateChatArtifactRequest {
    project_id: SageProjectId,
    chat_id: SageChatId,
    artifact_id: String,
    content: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateArtifactAnnotationRequest {
    project_id: SageProjectId,
    chat_id: SageChatId,
    artifact_id: String,
    #[serde(default)]
    version: Option<i64>,
    quote: String,
    anchor: String,
    comment: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResolveArtifactAnnotationRequest {
    project_id: SageProjectId,
    chat_id: SageChatId,
    artifact_id: String,
    annotation_id: String,
    resolved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DeleteArtifactAnnotationRequest {
    project_id: SageProjectId,
    chat_id: SageChatId,
    artifact_id: String,
    annotation_id: String,
}

fn artifact_error(error: sage_core::error::AppError) -> AcpIpcError {
    let text = sage_acp_protocol::contract::SafeText::new("message", error.public_message())
        .unwrap_or_else(|_| safe_message("Artifact operation failed."));
    match error {
        sage_core::error::AppError::InvalidRequest(_) => {
            AcpIpcError::InvalidRequest { message: text }
        }
        sage_core::error::AppError::ResourceLimit(_) => AcpIpcError::Capacity {
            resource: AcpCapacityResource::Storage,
            limit: sage_db::artifacts::MAX_ARTIFACTS_PER_CHAT as u64,
            message: text,
        },
        _ => internal_error(),
    }
}

fn ensure_chat_exists(
    state: &AppState,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
) -> Result<(), AcpIpcError> {
    let exists: Option<i64> = state
        .database
        .connection()
        .query_row(
            "SELECT 1 FROM chats WHERE project_id = ?1 AND id = ?2",
            rusqlite::params![project_id.as_str(), chat_id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| internal_error())?;
    if exists.is_none() {
        return Err(AcpIpcError::InvalidRequest {
            message: safe_message("That chat could not be found in this project."),
        });
    }
    Ok(())
}

fn emit_artifact_summary(
    app: &AppHandle,
    state: &AppState,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
) {
    if let Ok(record) =
        state
            .database
            .artifacts()
            .read_artifact(project_id, chat_id, artifact_id, None)
    {
        let payload = ArtifactUpdatedEventV1 {
            artifact: record.summary.into(),
            open: false,
            is_new: false,
            harness_label: None,
            active_block_text: None,
            active_section_offset: None,
            streaming: false,
        };
        let _ = app.emit_to("main", ARTIFACT_UPDATED_EVENT, &payload);
    }
}

async fn run_artifact_blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle, &AppState) -> Result<T, AcpIpcError> + Send + 'static,
) -> Result<T, AcpIpcError> {
    tauri::async_runtime::spawn_blocking(move || work(&app, &app.state::<AppState>()))
        .await
        .map_err(|_| internal_error())?
}

#[tauri::command]
pub(crate) async fn list_chat_artifacts(
    app: AppHandle,
    request: ListChatArtifactsRequest,
) -> Result<Vec<ArtifactSummaryDto>, AcpIpcError> {
    run_artifact_blocking(app, move |_, state| {
        ensure_chat_exists(state, &request.project_id, &request.chat_id)?;
        state
            .database
            .artifacts()
            .list_artifacts(request.project_id.as_str(), request.chat_id.as_str())
            .map(|items| items.into_iter().map(Into::into).collect())
            .map_err(artifact_error)
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_chat_artifact(
    app: AppHandle,
    request: ReadChatArtifactRequest,
) -> Result<ArtifactRecordDto, AcpIpcError> {
    run_artifact_blocking(app, move |_, state| {
        ensure_chat_exists(state, &request.project_id, &request.chat_id)?;
        state
            .database
            .artifacts()
            .read_artifact(
                request.project_id.as_str(),
                request.chat_id.as_str(),
                &request.artifact_id,
                request.version,
            )
            .map(Into::into)
            .map_err(artifact_error)
    })
    .await
}

#[tauri::command]
pub(crate) async fn update_chat_artifact(
    app: AppHandle,
    request: UpdateChatArtifactRequest,
) -> Result<ArtifactRecordDto, AcpIpcError> {
    run_artifact_blocking(app, move |app, state| {
        ensure_chat_exists(state, &request.project_id, &request.chat_id)?;
        let now_ms = now_millis();
        let record = state
            .database
            .artifacts()
            .update_artifact(&UpdateArtifactInput {
                project_id: request.project_id.as_str().to_owned(),
                chat_id: request.chat_id.as_str().to_owned(),
                turn_id: None,
                id: request.artifact_id.clone(),
                content: request.content,
                summary: request.summary,
                title: request.title,
                now_ms,
            })
            .map_err(artifact_error)?;
        emit_artifact_summary(
            app,
            state,
            request.project_id.as_str(),
            request.chat_id.as_str(),
            &request.artifact_id,
        );
        Ok(record.into())
    })
    .await
}

#[tauri::command]
pub(crate) async fn create_artifact_annotation(
    app: AppHandle,
    request: CreateArtifactAnnotationRequest,
) -> Result<ArtifactAnnotationDto, AcpIpcError> {
    run_artifact_blocking(app, move |app, state| {
        ensure_chat_exists(state, &request.project_id, &request.chat_id)?;
        let now_ms = now_millis();
        let annotation = state
            .database
            .artifacts()
            .create_annotation(&CreateAnnotationInput {
                id: uuid::Uuid::new_v4().to_string(),
                project_id: request.project_id.as_str().to_owned(),
                chat_id: request.chat_id.as_str().to_owned(),
                artifact_id: request.artifact_id.clone(),
                version: request.version,
                quote: request.quote,
                anchor: request.anchor,
                comment: request.comment,
                now_ms,
            })
            .map_err(artifact_error)?;
        emit_artifact_summary(
            app,
            state,
            request.project_id.as_str(),
            request.chat_id.as_str(),
            &request.artifact_id,
        );
        Ok(annotation.into())
    })
    .await
}

#[tauri::command]
pub(crate) async fn resolve_artifact_annotation(
    app: AppHandle,
    request: ResolveArtifactAnnotationRequest,
) -> Result<bool, AcpIpcError> {
    run_artifact_blocking(app, move |app, state| {
        ensure_chat_exists(state, &request.project_id, &request.chat_id)?;
        let now_ms = now_millis();
        let updated = state
            .database
            .artifacts()
            .set_annotation_resolved(
                request.project_id.as_str(),
                request.chat_id.as_str(),
                &request.artifact_id,
                &request.annotation_id,
                request.resolved,
                now_ms,
            )
            .map_err(artifact_error)?;
        if updated {
            emit_artifact_summary(
                app,
                state,
                request.project_id.as_str(),
                request.chat_id.as_str(),
                &request.artifact_id,
            );
        }
        Ok(updated)
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_artifact_annotation(
    app: AppHandle,
    request: DeleteArtifactAnnotationRequest,
) -> Result<bool, AcpIpcError> {
    run_artifact_blocking(app, move |app, state| {
        ensure_chat_exists(state, &request.project_id, &request.chat_id)?;
        let deleted = state
            .database
            .artifacts()
            .delete_annotation(
                request.project_id.as_str(),
                request.chat_id.as_str(),
                &request.artifact_id,
                &request.annotation_id,
            )
            .map_err(artifact_error)?;
        if deleted {
            emit_artifact_summary(
                app,
                state,
                request.project_id.as_str(),
                request.chat_id.as_str(),
                &request.artifact_id,
            );
        }
        Ok(deleted)
    })
    .await
}

#[cfg(test)]
mod tests {
    use crate::project_registry::create::ProjectCreateStore;
    use crate::workbench_persistence::store::WorkbenchStore;
    use sage_db::artifacts::{ArtifactKind, CreateArtifactInput, UpdateArtifactInput};

    #[test]
    fn lists_reads_annotates_and_resolves_scoped_to_chat() {
        let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
        let root = std::env::temp_dir().join(format!("sage-cmd-art-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let chat_id = database
            .bootstrap_snapshot()
            .unwrap()
            .active_tab_id
            .unwrap();

        database
            .artifacts()
            .create_artifact(&CreateArtifactInput {
                project_id: project.id.clone(),
                chat_id: chat_id.clone(),
                turn_id: None,
                id: "plan-1".into(),
                title: "Plan".into(),
                kind: ArtifactKind::Markdown,
                content: "# Title\nBody".into(),
                summary: "Summary".into(),
                actionable: true,
                now_ms: 100,
            })
            .unwrap();

        let listed = database
            .artifacts()
            .list_artifacts(&project.id, &chat_id)
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "plan-1");

        let updated = database
            .artifacts()
            .update_artifact(&UpdateArtifactInput {
                project_id: project.id.clone(),
                chat_id: chat_id.clone(),
                turn_id: None,
                id: "plan-1".into(),
                content: "# Title\nUpdated body".into(),
                summary: Some("Inline edit".into()),
                title: None,
                now_ms: 200,
            })
            .unwrap();
        assert_eq!(updated.summary.version, 2);
        assert_eq!(updated.content, "# Title\nUpdated body");

        let _ = std::fs::remove_dir_all(root);
    }
}

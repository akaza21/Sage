use crate::state::AppState;
use sage_acp_service::service::prompt_files::{
    StagedFiles, attachment,
    draft::DraftOwner,
    picked_images::{self, DraftImage},
    read::{Picked, read_picked},
    release_detached,
};
use sage_images::attachment::ImageAttachedContext;
use sage_workbench_store::project_registry::ProjectRegistryStore;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, Window};
use tauri_plugin_dialog::DialogExt;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FileOwner {
    project_id: String,
    chat_id: String,
    project_generation: u64,
}
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum StageOwner {
    Chat(FileOwner),
    Draft(DraftOwner),
}
type StageKey = (String, String, i64);
impl StageOwner {
    fn key(&self, state: &AppState, generation: u64) -> Result<StageKey, String> {
        match self {
            Self::Chat(owner) => validate(state, owner, generation)
                .map(|at| (owner.project_id.clone(), owner.chat_id.clone(), at)),
            Self::Draft(draft) => draft.key().map_err(|e| e.to_string()),
        }
    }
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PickKind {
    Files,
    Folder,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StageFilesRequest {
    owner: StageOwner,
    pick: PickKind,
    expected_revision: Option<String>,
    #[serde(default)]
    images: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedPick {
    files: Option<StagedFiles>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    images: Vec<ImageAttachedContext>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    draft_images: Vec<DraftImage>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StageTextRequest {
    owner: StageOwner,
    expected_revision: Option<String>,
    text: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemoveFileRequest {
    owner: StageOwner,
    revision: String,
    id: String,
}

fn validate(state: &AppState, owner: &FileOwner, generation: u64) -> Result<i64, String> {
    if owner.project_id.is_empty()
        || owner.chat_id.is_empty()
        || owner.project_id.len() > 512
        || owner.chat_id.len() > 512
        || owner.project_generation != generation
    {
        return Err("Attachment owner is stale or invalid.".into());
    }
    if state
        .database
        .active_project_id()
        .map_err(|_| "Cannot validate project.")?
        .as_deref()
        != Some(&owner.project_id)
    {
        return Err("Attachment project is not active.".into());
    }
    attachment(&state.database, &owner.project_id, &owner.chat_id)
        .map_err(|_| "Cannot validate attachment chat.")?
        .ok_or_else(|| "Attachment chat is unavailable.".into())
}

#[tauri::command]
pub(crate) async fn stage_prompt_files(
    app: AppHandle,
    window: Window,
    state: State<'_, AppState>,
    request: StageFilesRequest,
) -> Result<Option<StagedPick>, String> {
    let dialog = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Attach to prompt");
    let (pick, images) = (request.pick, request.images);
    stage_with(&state, request, move || {
        let picked = match pick {
            PickKind::Files => dialog.blocking_pick_files().unwrap_or_default(),
            PickKind::Folder => dialog.blocking_pick_folder().into_iter().collect(),
        };
        if picked.is_empty() {
            return Ok(None);
        }
        let paths = picked
            .into_iter()
            .map(|path| {
                path.into_path()
                    .ok()
                    .and_then(|path| path.to_str().map(str::to_owned))
                    .ok_or("Attachment path is not a UTF-8 local path.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        read_picked(&paths, images).map(Some)
    })
    .await
}

async fn stage_with<P>(
    state: &AppState,
    request: StageFilesRequest,
    pick_and_read: P,
) -> Result<Option<StagedPick>, String>
where
    P: FnOnce() -> Result<Option<Picked>, &'static str> + Send + 'static,
{
    let admission = std::sync::Arc::clone(&state.acp.file_stage_reader)
        .try_lock_owned()
        .map_err(|_| "Another attachment selection is being read.")?;
    let attached = request
        .owner
        .key(state, *state.project_transitions.lock().await)?;
    let (picked, admission) =
        tauri::async_runtime::spawn_blocking(move || (pick_and_read(), admission))
            .await
            .map_err(|_| "Attachment reader failed.")?;
    let Some(Picked { files, images }) = picked? else {
        return Ok(None);
    };
    let images = picked_images::prepare(images)
        .await
        .map_err(|e| e.to_string())?;
    drop(admission);
    let transition = state.project_transitions.lock().await;
    if request.owner.key(state, *transition)? != attached {
        return Err("Attachment chat tab changed during selection.".into());
    }
    let (project, chat, attached) = attached;
    let (stored, draft_images) = match &request.owner {
        StageOwner::Chat(_) if !images.is_empty() => {
            let database = state.database.clone();
            let (project, chat) = (project.clone(), chat.clone());
            let stored = tauri::async_runtime::spawn_blocking(move || {
                picked_images::store(&database, &project, &chat, &images).map_err(|e| e.to_string())
            })
            .await
            .map_err(|_| "Attachment reader failed.")??;
            (stored, Vec::new())
        }
        _ => (Vec::new(), picked_images::for_draft(images)),
    };
    let files = files
        .map(|resources| {
            release_detached(&state.acp.file_stages, &state.database);
            state
                .acp
                .file_stages
                .lock()
                .map_err(|_| "Attachment state is unavailable.")?
                .stage(
                    &project,
                    &chat,
                    attached,
                    request.expected_revision.as_deref(),
                    resources,
                )
                .map_err(str::to_owned)
        })
        .transpose()
        .inspect_err(|_| picked_images::unstore(&state.database, &project, &chat, &stored))?;
    drop(transition);
    Ok(Some(StagedPick {
        files,
        images: stored,
        draft_images,
    }))
}
#[tauri::command]
pub(crate) async fn stage_prompt_text(
    state: State<'_, AppState>,
    request: StageTextRequest,
) -> Result<StagedFiles, String> {
    stage_text(&state, request).await
}
pub(super) async fn stage_text(
    state: &AppState,
    request: StageTextRequest,
) -> Result<StagedFiles, String> {
    let transition = state.project_transitions.lock().await;
    let (project, chat, attached) = request.owner.key(state, *transition)?;
    release_detached(&state.acp.file_stages, &state.database);
    state
        .acp
        .file_stages
        .lock()
        .map_err(|_| "Attachment state is unavailable.")?
        .append_text(
            &project,
            &chat,
            attached,
            request.expected_revision.as_deref(),
            request.text,
        )
        .map_err(str::to_owned)
}
#[tauri::command]
pub(crate) async fn list_prompt_files(
    state: State<'_, AppState>,
    owner: StageOwner,
) -> Result<Option<StagedFiles>, String> {
    let transition = state.project_transitions.lock().await;
    let (project, chat, _) = owner.key(&state, *transition)?;
    release_detached(&state.acp.file_stages, &state.database);
    Ok(state
        .acp
        .file_stages
        .lock()
        .map_err(|_| "Attachment state is unavailable.")?
        .list(&project, &chat))
}
#[tauri::command]
pub(crate) async fn remove_prompt_file(
    state: State<'_, AppState>,
    request: RemoveFileRequest,
) -> Result<Option<StagedFiles>, String> {
    let transition = state.project_transitions.lock().await;
    let (project, chat, _) = request.owner.key(&state, *transition)?;
    release_detached(&state.acp.file_stages, &state.database);
    state
        .acp
        .file_stages
        .lock()
        .map_err(|_| "Attachment state is unavailable.")?
        .remove(&project, &chat, &request.revision, &request.id)
        .map_err(str::to_owned)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HandOffFilesRequest {
    from: StageOwner,
    to: StageOwner,
    revision: String,
}
#[tauri::command]
pub(crate) async fn hand_off_prompt_files(
    state: State<'_, AppState>,
    request: HandOffFilesRequest,
) -> Result<StagedFiles, String> {
    hand_off(&state, request).await
}
pub(super) async fn hand_off(
    state: &AppState,
    request: HandOffFilesRequest,
) -> Result<StagedFiles, String> {
    let transition = state.project_transitions.lock().await;
    let from = request.from.key(state, *transition)?;
    let to = request.to.key(state, *transition)?;
    release_detached(&state.acp.file_stages, &state.database);
    state
        .acp
        .file_stages
        .lock()
        .map_err(|_| "Attachment state is unavailable.")?
        .hand_off((&from.0, &from.1), (&to.0, &to.1, to.2), &request.revision)
        .map_err(str::to_owned)
}
#[tauri::command]
pub(crate) async fn release_draft_prompt_files(
    app: AppHandle,
    draft: DraftOwner,
) -> Result<(), String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let (project, token, _) = draft.key().map_err(|e| e.to_string())?;
        app.state::<AppState>()
            .acp
            .file_stages
            .lock()
            .map_err(|_| "Attachment state is unavailable.")?
            .release_draft(&project, &token);
        Ok(())
    })
    .await
    .map_err(|_| "Attachment state is unavailable.".to_owned())?
}

#[cfg(test)]
#[path = "prompt_file_commands/draft_tests.rs"]
mod draft_tests;
#[cfg(test)]
#[path = "prompt_file_commands/picked_images_tests.rs"]
mod picked_images_tests;
#[cfg(test)]
#[path = "prompt_file_commands/commands_tests.rs"]
mod tests;

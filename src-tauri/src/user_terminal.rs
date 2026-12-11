use std::sync::Arc;

use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId};
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    CloseRequest, CreateRequest, HandleResponse, ProjectLeaseGuard, ReadRequest, ReadResponse,
    ResizeRequest, TERMINAL_OUTPUT_EVENT, TerminalAuthority, TerminalAuthorityFuture,
    TerminalError, TerminalEventSink, TerminalIpcError, TerminalOutputPushEvent, TerminalScope,
    WriteRequest, check_platform_available, parse_decimal,
};
use tauri::{Emitter, State};

use crate::{project_registry::ProjectRootAuthorityStore, state::AppState};

struct TauriTerminalEventSink(tauri::AppHandle);

impl TerminalEventSink for TauriTerminalEventSink {
    fn emit_output(&self, event: TerminalOutputPushEvent) {
        let _ = self.0.emit_to("main", TERMINAL_OUTPUT_EVENT, &event);
    }
}

struct AppTerminalAuthority<'a>(&'a AppState);

impl TerminalAuthority for AppTerminalAuthority<'_> {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        Box::pin(async move {
            let context = self
                .0
                .lock_active_project(project, generation)
                .await
                .map_err(|_| TerminalError::InvalidScope)?;
            Ok(Box::new(context) as ProjectLeaseGuard<'a>)
        })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        Box::pin(async move {
            let context = self
                .0
                .lock_active_project(&scope.project, scope.generation)
                .await
                .map_err(|_| TerminalError::InvalidScope)?;
            if let Some(chat) = &scope.chat
                && !chat_tab_exists(&self.0.database, &scope.project, chat).await?
            {
                return Err(TerminalError::InvalidScope);
            }
            let root = self
                .0
                .database
                .selected_project_root_authority(&context)
                .map_err(|_| TerminalError::InvalidScope)?;
            Ok((Box::new(context) as ProjectLeaseGuard<'a>, root))
        })
    }
}

async fn chat_tab_exists(
    database: &sage_db::database::Database,
    project: &SageProjectId,
    chat: &SageChatId,
) -> Result<bool, TerminalError> {
    let database = database.clone();
    let project = project.clone();
    let chat = chat.clone();
    tauri::async_runtime::spawn_blocking(move || {
        sage_workbench_store::chat_tab_exists(&database, project.as_str(), chat.as_str())
    })
    .await
    .map_err(|_| TerminalError::Backend)?
    .map_err(|_| TerminalError::InvalidScope)
}

#[tauri::command]
pub(crate) async fn terminal_create(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: CreateRequest,
) -> Result<HandleResponse, TerminalIpcError> {
    check_platform_available()?;
    let scope = request.scope.parse()?;
    let created = state
        .terminals
        .create(
            &AppTerminalAuthority(&state),
            &scope,
            request.columns,
            request.rows,
            Some(Arc::new(TauriTerminalEventSink(app))),
        )
        .await?;
    Ok(HandleResponse::new(created.handle, created.shell_path))
}

#[tauri::command]
pub(crate) async fn terminal_write(
    state: State<'_, AppState>,
    request: WriteRequest,
) -> Result<(), TerminalIpcError> {
    check_platform_available()?;
    let scope = request.scope.parse()?;
    let handle = request.handle.parse()?;
    state
        .terminals
        .write_input(&AppTerminalAuthority(&state), &scope, handle, &request.text)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub(crate) async fn terminal_resize(
    state: State<'_, AppState>,
    request: ResizeRequest,
) -> Result<(), TerminalIpcError> {
    check_platform_available()?;
    let scope = request.scope.parse()?;
    let handle = request.handle.parse()?;
    state
        .terminals
        .resize(
            &AppTerminalAuthority(&state),
            &scope,
            handle,
            request.columns,
            request.rows,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub(crate) async fn terminal_read(
    state: State<'_, AppState>,
    request: ReadRequest,
) -> Result<ReadResponse, TerminalIpcError> {
    check_platform_available()?;
    let scope = request.scope.parse()?;
    let handle = request.handle.parse()?;
    let cursor = parse_decimal(&request.cursor)?;
    let page = state
        .terminals
        .read_output(
            &AppTerminalAuthority(&state),
            &scope,
            handle,
            cursor,
            request.wait,
        )
        .await?;
    Ok(ReadResponse::from_page(page))
}

#[tauri::command]
pub(crate) async fn terminal_close(
    state: State<'_, AppState>,
    request: CloseRequest,
) -> Result<(), TerminalIpcError> {
    check_platform_available()?;
    let scope = request.scope.parse()?;
    let handle = request.handle.parse()?;
    state
        .terminals
        .close(&AppTerminalAuthority(&state), &scope, handle)
        .await
        .map_err(Into::into)
}

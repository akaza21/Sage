pub(crate) mod archive;
pub(crate) mod image_artifacts;
pub(crate) mod queue;
pub(crate) mod search;

use sage_core::error::{AppError, AppResult};
use tauri::State;

use crate::{
    commands::editor::resource::build_lightweight_bootstrap_snapshot,
    preview_lifecycle::on_committed_project_transition_epoch, state::AppState,
};
use sage_db::database::Database;
use sage_domain::{
    chat::{MoveChatRequest, PinChatRequest, ProjectLayoutRequest, RenameChatRequest},
    project::ProjectTransitionResult,
};
use sage_workbench_store::chat::lifecycle::ChatRenameStore;
use sage_workbench_store::chat::lifecycle::create::ChatCreateStore;
use sage_workbench_store::chat::move_chat::ChatMoveStore;
use sage_workbench_store::chat::pin::ChatPinStore;
use sage_workbench_store::project_registry::ProjectRegistryStore;
use sage_workbench_store::workbench::persistence::store::WorkbenchStore;

const MAX_TRANSITION_EPOCH: u64 = 9_007_199_254_740_991;

#[tauri::command]
pub(crate) async fn create_chat(
    state: State<'_, AppState>,
    current_layout: Option<ProjectLayoutRequest>,
    expected_transition_epoch: u64,
    project_id: Option<String>,
    chat_id: Option<String>,
) -> Result<ProjectTransitionResult, String> {
    Ok(create_chat_inner(
        &state,
        current_layout,
        expected_transition_epoch,
        project_id,
        chat_id,
    )
    .await)
}

#[tauri::command]
pub(crate) async fn set_chat_project(
    state: State<'_, AppState>,
    current_layout: ProjectLayoutRequest,
    expected_transition_epoch: u64,
    chat_id: String,
    target_project_id: Option<String>,
) -> Result<ProjectTransitionResult, String> {
    Ok(execute_chat_transition(
        &state,
        expected_transition_epoch,
        "project changed before choosing the Chat project",
        move |database| {
            sage_workbench_store::private_chat::set_project(
                &database,
                &current_layout,
                &chat_id,
                target_project_id.as_deref(),
            )
        },
    )
    .await)
}

#[tauri::command]
pub(crate) async fn activate_chat(
    state: State<'_, AppState>,
    current_layout: ProjectLayoutRequest,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    Ok(activate_chat_inner(&state, current_layout, expected_transition_epoch).await)
}

#[tauri::command]
pub(crate) async fn rename_chat(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: RenameChatRequest,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    let (project_id, chat_id) = (request.project_id.clone(), request.chat_id.clone());
    let result = rename_chat_inner(&state, request, expected_transition_epoch).await;
    if result.committed {
        tauri::async_runtime::spawn_blocking(move || {
            use tauri::Manager;
            app.state::<AppState>()
                .acp
                .retitle_live_session(&project_id, &chat_id);
        });
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn pin_chat(
    state: State<'_, AppState>,
    request: PinChatRequest,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    Ok(execute_chat_transition(
        &state,
        expected_transition_epoch,
        "project changed before the requested Chat pin",
        move |database| database.pin_chat(&request),
    )
    .await)
}

#[tauri::command]
pub(crate) async fn move_chat(
    state: State<'_, AppState>,
    request: MoveChatRequest,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    Ok(execute_chat_transition(
        &state,
        expected_transition_epoch,
        "project changed before the requested Chat move",
        move |database| database.move_chat(&request),
    )
    .await)
}

pub(crate) async fn create_chat_inner(
    state: &AppState,
    current_layout: Option<ProjectLayoutRequest>,
    expected_transition_epoch: u64,
    project_id: Option<String>,
    chat_id: Option<String>,
) -> ProjectTransitionResult {
    execute_chat_transition(
        state,
        expected_transition_epoch,
        "project changed before the requested Chat creation",
        move |database| match project_id {
            None => sage_workbench_store::private_chat::create(
                &database,
                current_layout.as_ref(),
                &chat_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            ),
            Some(target) => {
                sage_workbench_store::private_chat::require_user_target(
                    &database.connection(),
                    &target,
                )?;
                let layout = current_layout.ok_or_else(|| {
                    AppError::InvalidRequest(
                        "Project Chat creation requires a current layout".into(),
                    )
                })?;
                database.create_chat_with_identity(&target, &layout, None, chat_id.as_deref())?;
                Ok(())
            }
        },
    )
    .await
}

async fn activate_chat_inner(
    state: &AppState,
    current_layout: ProjectLayoutRequest,
    expected_transition_epoch: u64,
) -> ProjectTransitionResult {
    execute_chat_transition_with_epoch_mode(
        state,
        expected_transition_epoch,
        "project changed before the requested Chat activation",
        false,
        move |database| {
            let Some(active_chat_id) = current_layout.active_tab_id.as_deref() else {
                return Err(AppError::InvalidRequest(
                    "Chat activation requires an active Chat tab".into(),
                ));
            };
            if !current_layout
                .tabs
                .iter()
                .any(|tab| tab.id == active_chat_id && tab.kind == "chat")
            {
                return Err(AppError::InvalidRequest(
                    "Chat activation target is not an attached Chat".into(),
                ));
            }
            database.persist_project_layout(&current_layout)
        },
    )
    .await
}

async fn rename_chat_inner(
    state: &AppState,
    request: RenameChatRequest,
    expected_transition_epoch: u64,
) -> ProjectTransitionResult {
    execute_chat_transition(
        state,
        expected_transition_epoch,
        "project changed before the requested Chat rename",
        move |database| database.rename_chat(&request),
    )
    .await
}

pub(crate) async fn execute_chat_transition(
    state: &AppState,
    expected_transition_epoch: u64,
    stale_message: &'static str,
    operation: impl FnOnce(Database) -> AppResult<()> + Send + 'static,
) -> ProjectTransitionResult {
    execute_chat_transition_with_epoch_mode(
        state,
        expected_transition_epoch,
        stale_message,
        true,
        operation,
    )
    .await
}

async fn execute_chat_transition_with_epoch_mode(
    state: &AppState,
    expected_transition_epoch: u64,
    stale_message: &'static str,
    bump_same_project_epoch: bool,
    operation: impl FnOnce(Database) -> AppResult<()> + Send + 'static,
) -> ProjectTransitionResult {
    let mut transition_epoch = state.project_transitions.lock().await;
    if *transition_epoch != expected_transition_epoch {
        return failed_transition(*transition_epoch, stale_message);
    }
    if *transition_epoch >= MAX_TRANSITION_EPOCH {
        return failed_transition(*transition_epoch, "project transition epoch exhausted");
    }
    let active_before = match state.database.active_project_id() {
        Ok(active) => active,
        Err(error) => return failed_transition(*transition_epoch, error.public_message()),
    };
    let database = state.database.clone();
    let mutation = tauri::async_runtime::spawn_blocking(move || operation(database))
        .await
        .map_err(|error| AppError::TaskInterrupted(error.to_string()))
        .and_then(std::convert::identity);
    if let Err(error) = mutation {
        if error.hides_detail() {
            tracing::warn!(%error, "Chat transition failed");
        }
        return failed_transition(*transition_epoch, error.public_message());
    }
    let project_changed =
        !matches!(state.database.active_project_id(), Ok(active) if active == active_before);
    if project_changed {
        *transition_epoch += 1;
        return crate::commands::project::finish_committed_project_transition(
            state,
            *transition_epoch,
        )
        .await;
    }
    if bump_same_project_epoch {
        *transition_epoch += 1;
        on_committed_project_transition_epoch(*transition_epoch);
    }
    match build_lightweight_bootstrap_snapshot(state, *transition_epoch).await {
        Ok(snapshot) => ProjectTransitionResult {
            committed: true,
            transition_epoch: *transition_epoch,
            snapshot: Some(snapshot),
            recovery_error: None,
        },
        Err(error) => ProjectTransitionResult {
            committed: true,
            transition_epoch: *transition_epoch,
            snapshot: None,
            recovery_error: Some(error.to_string()),
        },
    }
}

pub(crate) fn failed_transition(
    transition_epoch: u64,
    error: impl ToString,
) -> ProjectTransitionResult {
    ProjectTransitionResult {
        committed: false,
        transition_epoch,
        snapshot: None,
        recovery_error: Some(error.to_string()),
    }
}

#[cfg(test)]
mod atomic_creation_tests;

#[cfg(test)]
mod tests {
    use std::fs;

    use uuid::Uuid;

    use super::*;
    use crate::state::AppState;
    use crate::workbench::persistence::store::WorkbenchStore;
    use sage_domain::{
        chat::{ProjectLayoutRequest, RenameChatRequest, WorkbenchTab},
        resource::ResourceRef,
    };
    use sage_workbench_store::project_registry::create::ProjectCreateStore;
    use sage_workbench_store::session_events::SessionEventStore;

    #[test]
    fn native_chat_creation_returns_the_committed_projection_and_rejects_stale_intents() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let root = std::env::temp_dir().join(format!("sage-chat-command-{}", Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            let database_path = root.join("sage.db");
            let database = crate::database::open_database(&database_path).unwrap();
            let project = database.create_project_with_chat(&root).unwrap();
            let initial = database.bootstrap_snapshot().unwrap();
            let history = database
                .append_simulator_turn(
                    initial.active_tab_id.as_deref().unwrap(),
                    "first chat prompt",
                    "first chat answer",
                )
                .unwrap();
            let layout = ProjectLayoutRequest {
                project_id: project.id,
                tabs: initial.tabs,
                active_tab_id: initial.active_tab_id,
                selected_root_id: initial.selected_root_id,
                selected_resource: initial.selected_resource,
            };
            let state = AppState::new(database);

            let requested_id = Uuid::new_v4().to_string();
            let created = create_chat_inner(
                &state,
                Some(layout.clone()),
                0,
                Some(layout.project_id.clone()),
                Some(requested_id.clone()),
            )
            .await;
            assert!(created.committed);
            assert_eq!(created.transition_epoch, 1);
            let snapshot = created.snapshot.unwrap();
            assert_eq!(snapshot.tabs.len(), 2);
            assert_eq!(
                snapshot.active_tab_id,
                snapshot.tabs.last().map(|tab| tab.id.clone())
            );
            let second_chat_id = snapshot.active_tab_id.clone().unwrap();
            assert_eq!(second_chat_id, requested_id);

            let first_chat_id = layout.active_tab_id.clone().unwrap();
            let selected = activate_chat_inner(
                &state,
                ProjectLayoutRequest {
                    project_id: layout.project_id.clone(),
                    tabs: snapshot.tabs.clone(),
                    active_tab_id: Some(first_chat_id.clone()),
                    selected_root_id: snapshot.selected_root_id,
                    selected_resource: snapshot.selected_resource,
                },
                1,
            )
            .await;
            assert!(selected.committed);
            assert_eq!(selected.transition_epoch, 1);
            let selected = selected.snapshot.unwrap();
            assert_eq!(
                selected.active_tab_id.as_deref(),
                Some(first_chat_id.as_str())
            );
            assert_eq!(selected.session_id, Some(history.session_id));
            assert_eq!(selected.messages.len(), 2);
            assert_eq!(selected.messages[0].text, "first chat prompt");
            assert_eq!(selected.messages[1].text, "first chat answer");

            fs::write(root.join("notes.txt"), "current selection").unwrap();
            let selected_resource = ResourceRef {
                root_id: selected.selected_root_id.clone().unwrap(),
                relative_path: "notes.txt".into(),
            };
            let file_tab = WorkbenchTab {
                id: "file:notes".into(),
                kind: "file".into(),
                title: "notes.txt".into(),
                position: 2,
                pinned: false,
                dirty: true,
                status: None,
                updated_at: None,
                finished_at: None,
                resource: Some(selected_resource.clone()),
                repository: None,
                diff_ref: None,
                browser_url: None,
                owner_chat_id: None,
            };
            let current_layout = ProjectLayoutRequest {
                project_id: layout.project_id.clone(),
                tabs: selected
                    .tabs
                    .iter()
                    .cloned()
                    .chain(std::iter::once(file_tab.clone()))
                    .collect(),
                active_tab_id: Some(file_tab.id.clone()),
                selected_root_id: Some(selected_resource.root_id.clone()),
                selected_resource: Some(selected_resource.clone()),
            };

            let renamed = rename_chat_inner(
                &state,
                RenameChatRequest {
                    project_id: layout.project_id.clone(),
                    chat_id: second_chat_id.clone(),
                    title: "  Inactive renamed  ".into(),
                    current_layout: current_layout.clone(),
                },
                1,
            )
            .await;
            assert!(renamed.committed);
            assert_eq!(renamed.transition_epoch, 2);
            let renamed_snapshot = renamed.snapshot.unwrap();
            assert_eq!(
                renamed_snapshot.active_tab_id.as_deref(),
                Some(file_tab.id.as_str())
            );
            assert_eq!(renamed_snapshot.selected_resource, Some(selected_resource));
            let projected_file = renamed_snapshot
                .tabs
                .iter()
                .find(|tab| tab.id == file_tab.id)
                .unwrap();
            assert_eq!(projected_file.title, file_tab.title);
            assert_eq!(projected_file.position, file_tab.position);
            assert_eq!(projected_file.dirty, file_tab.dirty);
            assert_eq!(projected_file.resource.as_ref(), file_tab.resource.as_ref());
            assert_eq!(
                renamed_snapshot
                    .tabs
                    .iter()
                    .find(|tab| tab.id == second_chat_id)
                    .map(|tab| tab.title.as_str()),
                Some("Chat: Inactive renamed")
            );

            let stale_rename = rename_chat_inner(
                &state,
                RenameChatRequest {
                    project_id: layout.project_id.clone(),
                    chat_id: second_chat_id.clone(),
                    title: "Must not commit".into(),
                    current_layout,
                },
                1,
            )
            .await;
            assert!(!stale_rename.committed);
            assert_eq!(stale_rename.transition_epoch, 2);
            assert_eq!(
                state
                    .database
                    .connection()
                    .query_row(
                        "SELECT title FROM chats WHERE id=?1",
                        [&second_chat_id],
                        |row| row.get::<_, String>(0)
                    )
                    .unwrap(),
                "Chat: Inactive renamed"
            );

            let stale = create_chat_inner(
                &state,
                Some(layout.clone()),
                0,
                Some(layout.project_id.clone()),
                None,
            )
            .await;
            assert!(!stale.committed);
            assert_eq!(stale.transition_epoch, 2);
            assert!(stale.recovery_error.unwrap().contains("project changed"));
            assert_eq!(
                state
                    .database
                    .connection()
                    .query_row("SELECT COUNT(*) FROM chats", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                2
            );
            drop(state);

            let reopened = crate::database::open_database(&database_path).unwrap();
            let restarted = reopened.bootstrap_snapshot().unwrap();
            assert_eq!(
                restarted.active_tab_id.as_deref(),
                Some(file_tab.id.as_str())
            );
            assert_eq!(
                restarted.selected_resource.as_ref(),
                file_tab.resource.as_ref()
            );
            assert_eq!(
                restarted
                    .tabs
                    .iter()
                    .find(|tab| tab.id == second_chat_id)
                    .map(|tab| tab.title.as_str()),
                Some("Chat: Inactive renamed")
            );
            drop(reopened);
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn committed_chat_transition_stops_the_previous_epoch_preview_but_a_stale_one_does_not() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let root = std::env::temp_dir().join(format!("sage-chat-preview-{}", Uuid::new_v4()));
            fs::create_dir_all(&root).unwrap();
            let database =
                crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
            let project = database.create_project_with_chat(&root).unwrap();
            let initial = database.bootstrap_snapshot().unwrap();
            let layout = ProjectLayoutRequest {
                project_id: project.id,
                tabs: initial.tabs,
                active_tab_id: initial.active_tab_id,
                selected_root_id: initial.selected_root_id,
                selected_resource: initial.selected_resource,
            };
            let state = AppState::new(database);
            let preview = crate::commands::project::app_preview::ServingPreview::start(0);

            let stale = create_chat_inner(
                &state,
                Some(layout.clone()),
                1,
                Some(layout.project_id.clone()),
                None,
            )
            .await;
            assert!(!stale.committed);
            assert!(
                preview.is_serving(),
                "a rejected transition must not stop the current Preview"
            );

            let created = create_chat_inner(
                &state,
                Some(layout.clone()),
                0,
                Some(layout.project_id.clone()),
                None,
            )
            .await;
            assert!(created.committed);
            assert_eq!(created.transition_epoch, 1);
            assert!(!preview.is_serving());
            fs::remove_dir_all(root).unwrap();
        });
    }
}

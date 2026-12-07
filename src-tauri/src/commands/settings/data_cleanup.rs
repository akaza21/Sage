use std::sync::{Arc, Mutex, PoisonError};

use tauri::State;

use crate::{
    commands::chat::{execute_chat_transition, failed_transition},
    state::AppState,
};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_service::service::explicit_close_deadline;
use sage_domain::project::ProjectTransitionResult;
use sage_workbench_store::{
    data_cleanup::{CleanupOutcome, CleanupScope, DataCleanupStore, MAX_RELEASED_CHATS},
    data_cleanup_stale::{StaleChatStore, stale_scope},
};

#[tauri::command]
pub(crate) async fn delete_archived_chats(
    state: State<'_, AppState>,
    project_id: String,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    Ok(clean_up(
        &state,
        vec![project_id],
        CleanupScope::Archived,
        expected_transition_epoch,
    )
    .await)
}

#[tauri::command]
pub(crate) async fn remove_project(
    state: State<'_, AppState>,
    project_id: String,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    Ok(clean_up(
        &state,
        vec![project_id],
        CleanupScope::Project,
        expected_transition_epoch,
    )
    .await)
}

#[tauri::command]
pub(crate) async fn count_stale_chats(
    state: State<'_, AppState>,
    cutoff: i64,
) -> Result<u64, String> {
    stale_scope(cutoff, sage_core::time::now_millis())
        .and_then(|scope| state.database.stale_chat_count(scope))
        .map_err(|error| error.public_message())
}

#[tauri::command]
pub(crate) async fn delete_stale_chats(
    state: State<'_, AppState>,
    cutoff: i64,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    let scoped = stale_scope(cutoff, sage_core::time::now_millis())
        .and_then(|scope| Ok((scope, state.database.stale_projects(scope)?)));
    Ok(match scoped {
        Ok((scope, projects)) => clean_up(&state, projects, scope, expected_transition_epoch).await,
        Err(error) => {
            let epoch = *state.project_transitions.lock().await;
            failed_transition(epoch, error.public_message())
        }
    })
}

pub(crate) async fn clean_up(
    state: &AppState,
    projects: Vec<String>,
    scope: CleanupScope,
    expected_transition_epoch: u64,
) -> ProjectTransitionResult {
    let epoch = *state.project_transitions.lock().await;
    if epoch != expected_transition_epoch {
        return failed_transition(epoch, "project changed before the requested cleanup");
    }
    let mut release = Vec::new();
    for project in &projects {
        let left = (MAX_RELEASED_CHATS - release.len() as i64).max(0);
        let admitted = state
            .database
            .admit_cleanup(project, scope)
            .and_then(|()| state.database.cleanup_chat_ids(project, scope, left));
        match admitted {
            Ok(chats) => release.extend(chats.into_iter().map(|chat| (project.clone(), chat))),
            Err(error) => {
                let epoch = *state.project_transitions.lock().await;
                return failed_transition(epoch, error.public_message());
            }
        }
    }
    release_runtimes(state, &release, scope).await;
    let refusal = Arc::new(Mutex::new(None));
    let stopped = refusal.clone();
    let mut result = execute_chat_transition(
        state,
        expected_transition_epoch,
        "project changed before the requested cleanup",
        move |database| {
            let mut deleted = 0;
            let mut first_refusal = None;
            for project in &projects {
                let outcome =
                    database
                        .clean_up(project, scope)
                        .unwrap_or_else(|error| CleanupOutcome {
                            deleted: 0,
                            refusal: Some(error),
                        });
                deleted += outcome.deleted;
                if first_refusal.is_none() {
                    first_refusal = outcome.refusal;
                }
            }
            tracing::info!(deleted, ?scope, "old data cleaned up");
            match first_refusal {
                Some(error) if deleted == 0 => Err(error),
                refusal => {
                    *stopped.lock().unwrap_or_else(PoisonError::into_inner) =
                        refusal.map(|error| error.public_message());
                    Ok(())
                }
            }
        },
    )
    .await;
    if result.committed {
        if let Some(message) = refusal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            result.recovery_error = Some(match result.recovery_error.take() {
                Some(earlier) => format!("{earlier} {message}"),
                None => message,
            });
        }
        crate::commands::chat::archive::forget_read_marks_of_deleted_chats(
            &state.database,
            &state.settings,
        );
        sage_workbench_store::settings_store::forget_removed_chat_access(
            &state.database,
            &state.settings,
        );
    }
    result
}

async fn release_runtimes(state: &AppState, chats: &[(String, String)], scope: CleanupScope) {
    let deadline = explicit_close_deadline();
    for (project, chat) in chats {
        let (Ok(project_id), Ok(chat_id)) = (
            SageProjectId::parse(project.clone()),
            SageChatId::parse(chat.clone()),
        ) else {
            continue;
        };
        if let Err(refusal) = state
            .acp
            .release_chat_runtime_until(&project_id, &chat_id, deadline, || {
                state.database.still_in_scope(project, chat, scope)
            })
            .await
        {
            tracing::debug!(?refusal, "Chat runtime not released before cleanup");
        }
    }
}

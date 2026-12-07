use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId, SageTurnId},
    intent::ExternalId,
};
use sage_acp_store::store::chat_fork::{ForkSource, fork_source};
use sage_domain::{chat::ProjectLayoutRequest, project::ProjectTransitionResult};
use sage_workbench_store::chat::fork::{ChatForkStore, FORK_UNFINISHED, ForkChatError};
use tauri::{Manager, State};

use crate::state::AppState;

pub(crate) fn stale(epoch: u64, expected: u64, action: &str) -> Result<(), String> {
    if epoch != expected || epoch >= 9_007_199_254_740_991 {
        return Err(format!("Project changed before {action}"));
    }
    Ok(())
}

pub(crate) async fn committed_transition(
    state: &AppState,
    epoch: &mut u64,
) -> ProjectTransitionResult {
    *epoch += 1;
    crate::preview_lifecycle::on_committed_project_transition_epoch(*epoch);
    let snapshot =
        crate::commands::editor::resource::build_lightweight_bootstrap_snapshot(state, *epoch)
            .await;
    ProjectTransitionResult {
        committed: true,
        transition_epoch: *epoch,
        snapshot: snapshot.as_ref().ok().cloned(),
        recovery_error: snapshot.err().map(|error| error.to_string()),
    }
}

#[tauri::command]
pub(crate) async fn fork_chat(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    current_layout: ProjectLayoutRequest,
    chat_id: String,
    turn_id: String,
    expected_transition_epoch: u64,
) -> Result<ProjectTransitionResult, String> {
    let project = SageProjectId::parse(current_layout.project_id.clone())
        .map_err(|error| error.to_string())?;
    let chat = SageChatId::parse(chat_id).map_err(|error| error.to_string())?;
    let turn = SageTurnId::parse(turn_id).map_err(|error| error.to_string())?;
    let source = {
        let epoch = state.project_transitions.lock().await;
        stale(*epoch, expected_transition_epoch, "forking the chat")?;
        fork_source(&state.database.connection(), &project, &chat, &turn).map_err(|error| {
            match error {
                sage_acp_store::store::StoreError::RewindUnavailable { reason } => {
                    reason.to_owned()
                }
                _ => "This chat can't be forked from this answer".to_owned(),
            }
        })?
    };
    let handle = app.clone();
    let native_source = source.clone();
    let external = tauri::async_runtime::spawn_blocking(move || {
        handle
            .state::<AppState>()
            .acp
            .fork_native_session(&native_source)
    })
    .await
    .map_err(|_| "The fork did not finish; try again".to_owned())?
    .map_err(|error| error.to_string())?;
    let mut epoch = state.project_transitions.lock().await;
    let committed = match stale(*epoch, expected_transition_epoch, "forking the chat") {
        Err(error) => ForkCommit::Refused(error),
        Ok(()) => {
            let database = state.database.clone();
            let layout = current_layout.clone();
            let (source, external) = (source.clone(), external.clone());
            match tauri::async_runtime::spawn_blocking(move || {
                database.create_fork_chat(&layout, &source, &external)
            })
            .await
            {
                Ok(Ok(_)) => ForkCommit::Committed,
                Ok(Err(error @ ForkChatError::Refused(_))) => {
                    ForkCommit::Refused(error.to_string())
                }
                Ok(Err(ForkChatError::CommitUnknown(error))) => {
                    tracing::warn!(%error, "fork Chat commit failed; the native fork is kept");
                    ForkCommit::Unknown
                }
                Err(_) => ForkCommit::Unknown,
            }
        }
    };
    let release = release_after(&committed);
    let result = match committed {
        ForkCommit::Unknown => return Err(FORK_UNFINISHED.to_owned()),
        ForkCommit::Refused(error) => {
            drop(epoch);
            if let Some(committed) = release {
                release_fork(&app, source, external, committed);
            }
            return Err(error);
        }
        ForkCommit::Committed => committed_transition(&state, &mut epoch).await,
    };
    drop(epoch);
    if let Some(committed) = release {
        release_fork(&app, source, external, committed);
    }
    Ok(result)
}

#[derive(Debug)]
enum ForkCommit {
    Committed,
    Refused(String),
    Unknown,
}

fn release_after(commit: &ForkCommit) -> Option<bool> {
    match commit {
        ForkCommit::Committed => Some(true),
        ForkCommit::Refused(_) => Some(false),
        ForkCommit::Unknown => None,
    }
}

fn release_fork(app: &tauri::AppHandle, source: ForkSource, fork: ExternalId, committed: bool) {
    let handle = app.clone();
    drop(tauri::async_runtime::spawn_blocking(move || {
        handle
            .state::<AppState>()
            .acp
            .release_native_fork(&source, &fork, committed)
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refusal_before_the_commit_deletes_the_native_fork() {
        assert_eq!(release_after(&ForkCommit::Committed), Some(true));
        assert_eq!(
            release_after(&ForkCommit::Refused("stale".into())),
            Some(false)
        );
        assert_eq!(release_after(&ForkCommit::Unknown), None);
    }
}

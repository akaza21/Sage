use serde::Deserialize;
use tauri::State;

use crate::state::AppState;
use sage_acp_core::{
    command_list::{AvailableCommand, CommandDispatch, CommandList, CommandMark},
    session_action::SessionAction,
};
use sage_acp_protocol::{contract::RequiredText, scheduler::RuntimeOwner};
use sage_acp_service::{
    attached_context::AttachedContexts,
    ipc::{
        AcpIpcError, AcpMutationResponse, ActivateAcpSessionRequest, SendAcpTurnFailure,
        SendAcpTurnRequest, SteerAcpTurnRequest, validate_base_intent,
    },
    transcript_quote::Prompt,
};

use super::errors::{intent_error, internal_error, safe_message};
use super::helpers::snapshot_for;
use super::session_operations;
use super::sign_in_evidence;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunCommandRequest {
    #[serde(flatten)]
    pub(crate) session: ActivateAcpSessionRequest,
    pub(crate) expected_commands_revision: u64,
    pub(crate) name: RequiredText<128>,
    pub(crate) input: Option<RequiredText<16384>>,
}

fn unavailable() -> AcpIpcError {
    AcpIpcError::Rejected {
        message: safe_message(
            "The live command list changed or is unavailable; reload it before running a command.",
        ),
    }
}
async fn list(
    state: &AppState,
    request: &ActivateAcpSessionRequest,
) -> Result<std::sync::Arc<sage_acp_core::command_list::CommandState>, AcpIpcError> {
    let (_transition, snapshot) = snapshot_for(
        state,
        request.project_id.clone(),
        request.project_generation,
        request.chat_id.clone(),
    )
    .await?;
    validate_base_intent(
        &request.project_id,
        request.project_generation,
        &request.chat_id,
        request.expected_projection_revision,
        &snapshot,
    )
    .map_err(intent_error)?;
    if snapshot.session_id.as_ref() != Some(&request.session_id)
        || snapshot.runtime_epoch != Some(request.runtime_epoch)
    {
        return Err(unavailable());
    }
    state
        .acp
        .available_commands(&RuntimeOwner {
            project_id: request.project_id.clone(),
            chat_id: request.chat_id.clone(),
            session_id: request.session_id.clone(),
            runtime_epoch: request.runtime_epoch,
        })
        .ok_or_else(unavailable)
}

#[tauri::command]
pub(crate) async fn list_acp_commands(
    state: State<'_, AppState>,
    request: ActivateAcpSessionRequest,
) -> Result<CommandList, AcpIpcError> {
    list(&state, &request).await.map(|v| v.snapshot())
}

#[tauri::command]
pub(crate) async fn refresh_acp_commands(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: ActivateAcpSessionRequest,
) -> Result<(), AcpIpcError> {
    list(&state, &request).await?;
    let owner = RuntimeOwner {
        project_id: request.project_id,
        chat_id: request.chat_id,
        session_id: request.session_id,
        runtime_epoch: request.runtime_epoch,
    };
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        app.state::<AppState>().acp.refresh_commands(owner)
    })
    .await
    .map_err(|_| internal_error())?
    .map_err(|_| unavailable())
}

#[tauri::command]
pub(crate) async fn run_acp_command(
    state: State<'_, AppState>,
    request: RunCommandRequest,
) -> Result<AcpMutationResponse, SendAcpTurnFailure> {
    run(&state, request).await
}
pub(crate) async fn run(
    state: &AppState,
    request: RunCommandRequest,
) -> Result<AcpMutationResponse, SendAcpTurnFailure> {
    run_command_turn(state, request, None).await
}

pub(crate) async fn run_command_turn(
    state: &AppState,
    request: RunCommandRequest,
    current_turn: Option<(
        sage_acp_protocol::contract::SageTurnId,
        sage_acp_protocol::contract::EntityRevision,
    )>,
) -> Result<AcpMutationResponse, SendAcpTurnFailure> {
    use session_operations::prompt_not_dispatched;
    let commands = list(state, &request.session)
        .await
        .map_err(prompt_not_dispatched)?;
    let name = request.name.as_str();
    if name
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '/')
    {
        return Err(prompt_not_dispatched(unavailable()));
    }
    let input = request.input.as_ref().map(RequiredText::as_str);
    let text = match input {
        Some(input) => format!("/{name} {input}"),
        None => format!("/{name}"),
    };
    let listed = commands
        .command(request.expected_commands_revision, &text)
        .map_err(|_| prompt_not_dispatched(unavailable()))?;
    let prompt = command_prompt(&listed, input, text, request.expected_commands_revision)
        .map_err(prompt_not_dispatched)?;
    let r = request.session;
    if let Some((turn_id, expected_turn_revision)) = current_turn {
        return session_operations::steer_command_turn(
            state,
            SteerAcpTurnRequest {
                project_id: r.project_id,
                project_generation: r.project_generation,
                chat_id: r.chat_id,
                expected_projection_revision: r.expected_projection_revision,
                client_intent_id: r.client_intent_id,
                session_id: r.session_id,
                runtime_epoch: r.runtime_epoch,
                turn_id,
                expected_turn_revision,
                prompt,
                attached_context: AttachedContexts::default(),
            },
        )
        .await;
    }
    sign_in_evidence::send_acp_turn_inner(
        state,
        SendAcpTurnRequest::Session {
            project_id: r.project_id,
            project_generation: r.project_generation,
            chat_id: r.chat_id,
            expected_projection_revision: r.expected_projection_revision,
            client_intent_id: r.client_intent_id,
            session_id: r.session_id,
            runtime_epoch: r.runtime_epoch,
            prompt,
            attached_context: AttachedContexts::default(),
            staged: None,
        },
    )
    .await
}

fn command_prompt(
    listed: &AvailableCommand,
    input: Option<&str>,
    text: String,
    revision: u64,
) -> Result<Prompt, AcpIpcError> {
    let mut prompt = match listed.dispatch {
        CommandDispatch::Panel(_) => {
            return Err(AcpIpcError::InvalidRequest {
                message: safe_message("This command opens a panel and sends nothing."),
            });
        }
        CommandDispatch::Action => {
            let action = SessionAction::from_command(&listed.name, input).ok_or_else(|| {
                AcpIpcError::InvalidRequest {
                    message: safe_message("This command does not take that input."),
                }
            })?;
            let mut prompt =
                Prompt::new("sessionAction", action.prompt_text()).map_err(|_| unavailable())?;
            prompt.action = Some(action);
            prompt
        }
        _ => Prompt::new("command", text).map_err(|_| unavailable())?,
    };
    prompt.command_revision = Some(revision);
    prompt.command = Some(CommandMark {
        name: listed.name.clone(),
        source: listed.source,
    });
    Ok(prompt)
}

#[cfg(test)]
#[path = "slash_commands_ipc_tests.rs"]
mod ipc_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_request_requires_session_authority_and_bounded_input() {
        let value = serde_json::json!({"projectId":"p","projectGeneration":"1","chatId":"c","sessionId":"s","runtimeEpoch":"1","expectedProjectionRevision":"0","clientIntentId":"i","expectedCommandsRevision":1,"name":"plan","input":"task"});
        let request: RunCommandRequest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(request.name.as_str(), "plan");
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("runtimeEpoch");
        assert!(serde_json::from_value::<RunCommandRequest>(missing).is_err());
        let mut oversized = value;
        oversized["input"] = serde_json::json!("x".repeat(16385));
        assert!(serde_json::from_value::<RunCommandRequest>(oversized).is_err());
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    use sage_acp_core::command_list::{CommandPanel, CommandSource};

    fn listed(name: &str, dispatch: CommandDispatch) -> AvailableCommand {
        AvailableCommand::new(name, "", None, CommandSource::Builtin, dispatch).unwrap()
    }

    #[test]
    fn an_action_command_runs_as_its_session_action_and_keeps_its_mark() {
        let review = listed("review", CommandDispatch::Action);
        let prompt =
            command_prompt(&review, Some("base main"), "/review base main".into(), 3).unwrap();
        assert_eq!(prompt.as_str(), "/review base main");
        assert_eq!(
            serde_json::to_value(prompt.action.as_ref().unwrap()).unwrap(),
            serde_json::json!({"kind":"review","target":{"kind":"baseBranch","branch":"main"}})
        );
        assert_eq!(prompt.command_revision, Some(3));
        assert_eq!(
            prompt.command,
            Some(CommandMark {
                name: "review".into(),
                source: CommandSource::Builtin
            })
        );
        let compact = listed("compact", CommandDispatch::Action);
        assert!(command_prompt(&compact, Some("now"), "/compact now".into(), 3).is_err());
        let status = listed("status", CommandDispatch::Panel(CommandPanel::Status));
        assert!(command_prompt(&status, None, "/status".into(), 3).is_err());
        let plan = listed("plan", CommandDispatch::Prompt);
        let prompt = command_prompt(&plan, Some("it"), "/plan it".into(), 3).unwrap();
        assert_eq!(
            (prompt.as_str(), prompt.action.is_none()),
            ("/plan it", true)
        );
    }
}

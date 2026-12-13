//! Prompt construction (`@file` mentions, binary `PromptImages`, slash commands),
//! native mid-turn continuous steering (`dispatch_session_steer`), and native Goal mutations.

use sage_acp_core::{
    AvailableCommand, CommandDispatch, CommandMark, CommandSource, GoalAction, GoalCommand, Prompt,
    SessionAction,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, RequiredText, SageAgentSessionId, SageChatId, SageProjectId,
    SageTurnId,
};
use sage_acp_protocol::intent::{BindingId, ImageMediaType};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostCancelIntent, HostPromptIntent, HostSteerIntent};
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::PrepareTurnCommand;
use sage_core::error::{AppError, AppResult};
use sage_workbench_store::ProjectRegistryStore as _;

use super::model_discovery::SteerTurnRequest;
use super::{BackendEvent, BackendRuntime, RuntimeInner};

fn bad_req(err: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(err.to_string())
}

/// Parses `/goal <objective>`, `/goal pause`, or `/goal clear` into a native `GoalAction`.
pub(super) fn parse_slash_goal_action(raw: &str) -> Option<GoalAction> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("/goal")
        .filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))?;
    let body = rest.trim();
    if body.is_empty() {
        return None;
    }
    if body.eq_ignore_ascii_case("clear") {
        Some(GoalAction::ClearExisting)
    } else if body.eq_ignore_ascii_case("pause") {
        Some(GoalAction::PauseExisting)
    } else {
        Some(GoalAction::Set {
            objective: body.to_owned(),
        })
    }
}

/// Builds a protocol `Prompt`, attaching `command_revision`, `command`, `SessionAction`,
/// resolved workspace `@file` mentions, and normalized binary `PromptImages`.
pub(super) fn build_session_prompt(
    inner: &RuntimeInner,
    owner: &RuntimeOwner,
    binding_id: &str,
    prompt_text: &str,
    raw_images: &[(ImageMediaType, Vec<u8>)],
) -> AppResult<Prompt> {
    let mut prompt = if prompt_text.starts_with('/')
        && let Some(state) = inner.acp.available_commands(owner)
    {
        let list = state.snapshot();
        if let Some(listed) = list.find(list.revision, prompt_text) {
            build_command_prompt(listed, prompt_text, list.revision)?
        } else {
            Prompt::new("prompt", prompt_text)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?
        }
    } else {
        Prompt::new("prompt", prompt_text).map_err(|e| AppError::InvalidRequest(e.to_string()))?
    };
    if !raw_images.is_empty() {
        let images = sage_acp_service::prepare_prompt_images(binding_id, raw_images)?;
        if sage_acp_service::requires_prompt_image_echo_fit(binding_id)
            && !images.echo_fits(prompt.as_str())
        {
            return Err(AppError::InvalidRequest(
                "Attached images exceed this harness's prompt frame size limit.".into(),
            ));
        }
        prompt.images = images;
    }
    let tokens: Vec<String> = sage_acp_service::mention_tokens(prompt_text)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if !tokens.is_empty()
        && let Ok(root_recs) = inner.database.root_records(owner.project_id.as_str())
    {
        let roots: Vec<sage_acp_service::MentionRoot> = root_recs
            .into_iter()
            .filter_map(|r| {
                let ws = sage_workspace::Workspace::open(
                    owner.project_id.as_str(),
                    &r.id,
                    std::path::Path::new(&r.absolute_path),
                )
                .ok()?;
                let name = std::path::Path::new(&r.absolute_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| r.id.clone());
                Some(sage_acp_service::MentionRoot {
                    workspace: ws,
                    name,
                })
            })
            .collect();
        if !roots.is_empty() {
            prompt.mentions = sage_acp_service::resolve_mentions(
                &tokens,
                &roots,
                false,
                sage_core::limits::prompt_files::TOTAL_BYTES,
            );
        }
    }
    Ok(prompt)
}

/// Translates a matched advertised slash command into a protocol `Prompt` with command metadata.
pub fn build_command_prompt(
    listed: &AvailableCommand,
    text: &str,
    revision: u64,
) -> AppResult<Prompt> {
    let input = text
        .split_once(char::is_whitespace)
        .map(|(_, rest)| rest.trim())
        .filter(|s| !s.is_empty());
    let mut prompt = match listed.dispatch {
        CommandDispatch::Panel(_) => {
            return Err(AppError::InvalidRequest(
                "This command opens a panel and sends nothing.".into(),
            ));
        }
        CommandDispatch::Action => {
            let action = SessionAction::from_command(&listed.name, input).ok_or_else(|| {
                AppError::InvalidRequest("This command does not take that input.".into())
            })?;
            let mut prompt = Prompt::new("sessionAction", action.prompt_text())
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
            prompt.action = Some(action);
            prompt
        }
        _ => Prompt::new("command", text).map_err(|e| AppError::InvalidRequest(e.to_string()))?,
    };
    prompt.command_revision = Some(revision);
    prompt.command = Some(CommandMark {
        name: listed.name.clone(),
        source: listed.source,
    });
    Ok(prompt)
}

impl BackendRuntime {
    pub fn cancel_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        binding_id: &str,
    ) -> AppResult<()> {
        let project_id = SageProjectId::parse(project_id).map_err(bad_req)?;
        let chat_id = SageChatId::parse(chat_id).map_err(bad_req)?;
        let session_id = SageAgentSessionId::parse(session_id).map_err(bad_req)?;
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(bad_req)?;
        let runtime_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.runtime_epoch)
            .ok_or_else(|| bad_req("Session has no active runtime epoch to cancel."))?;
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        let intent = HostCancelIntent {
            owner,
            turn_id: SageTurnId::parse(turn_id).map_err(bad_req)?,
            client_intent_id: ClientIntentId::new(),
            now_millis: sage_core::time::now_millis(),
        };
        let binding = BindingId::new("bindingId", binding_id).map_err(bad_req)?;
        self.inner
            .acp
            .dispatch_session_cancel(&binding, intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("cancel failed: {e:?}")))
    }

    /// Cancels an active turn off the GPUI UI thread and notifies projection/toast listeners.
    pub fn cancel_turn_async(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        turn_id: String,
        binding_id: String,
    ) {
        let rt = self.clone();
        let emit_rt = self.clone();
        self.inner.tokio.spawn(async move {
            let pid = project_id.clone();
            let cid = chat_id.clone();
            let res = tokio::task::spawn_blocking(move || {
                rt.cancel_turn(&pid, &cid, &session_id, &turn_id, &binding_id)
            })
            .await;
            emit_rt.emit(BackendEvent::ProjectionChanged {
                project_id,
                chat_id,
            });
            match res {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    tracing::warn!(%err, "cancel_turn_async returned error");
                }
                Err(err) => {
                    emit_rt.emit(BackendEvent::Toast {
                        message: format!("Stop failed: {err}"),
                        is_error: true,
                    });
                }
            }
        });
    }

    pub fn resolve_permission(&self, intent: PermissionDecisionIntent) -> AppResult<()> {
        self.inner
            .acp
            .resolve_permission_decision(intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("permission failed: {e:?}")))
    }

    /// Dispatches a continuous mid-turn follow-up via native `dispatch_session_steer` when the
    /// active harness supports `active_turn_steer`; emits `SteerAccepted` (removing the
    /// `↳ Waiting to be read` badge) or `SteerFallback` (letting turn-end drain deliver it).
    pub fn steer_turn_async(&self, req: SteerTurnRequest) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            if rt.steer_turn_inner(&req).is_ok() {
                rt.emit(BackendEvent::SteerAccepted {
                    chat_id: req.chat_id.clone(),
                    queue_id: req.queue_id,
                });
                rt.emit(BackendEvent::ProjectionChanged {
                    project_id: req.project_id,
                    chat_id: req.chat_id,
                });
            } else {
                rt.emit(BackendEvent::SteerFallback {
                    chat_id: req.chat_id,
                    queue_id: req.queue_id,
                });
            }
        });
    }

    fn steer_turn_inner(&self, req: &SteerTurnRequest) -> AppResult<()> {
        let project_id = SageProjectId::parse(&req.project_id).map_err(bad_req)?;
        let chat_id = SageChatId::parse(&req.chat_id).map_err(bad_req)?;
        let session_id = SageAgentSessionId::parse(&req.session_id).map_err(bad_req)?;
        let turn_id = SageTurnId::parse(&req.turn_id).map_err(bad_req)?;
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(bad_req)?;
        let runtime_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.runtime_epoch)
            .ok_or_else(|| bad_req("No active epoch to steer."))?;
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        let prompt = build_session_prompt(
            &self.inner,
            &owner,
            &req.binding_id,
            &req.prompt_text,
            &req.images,
        )?;
        let binding = BindingId::new("bindingId", &req.binding_id).map_err(bad_req)?;
        let client_message_id =
            RequiredText::new("clientMessageId", uuid::Uuid::new_v4().to_string())
                .map_err(bad_req)?;
        self.inner
            .acp
            .dispatch_session_steer(
                &binding,
                HostSteerIntent {
                    owner,
                    turn_id,
                    prompt,
                    client_message_id,
                },
            )
            .map(|_| ())
            .map_err(|_| AppError::InvalidRequest("steer unavailable".into()))
    }

    /// Translates a `GoalCommand` returned by `mutate_goal` (Claude / Antigravity)
    /// into a protocol `Prompt` with `command_revision` and builtin `CommandMark`.
    pub fn build_goal_command_prompt(goal_cmd: &GoalCommand) -> AppResult<Prompt> {
        let input = goal_cmd.input.as_str().trim();
        let cmd_text = if input.is_empty() {
            format!("/{}", goal_cmd.name.as_str())
        } else {
            format!("/{} {input}", goal_cmd.name.as_str())
        };
        let mut prompt = Prompt::new("command", cmd_text)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        prompt.command_revision = Some(goal_cmd.revision);
        prompt.command = Some(CommandMark {
            name: goal_cmd.name.as_str().to_owned(),
            source: CommandSource::Builtin,
        });
        Ok(prompt)
    }

    /// Executes a native session Goal mutation (`PauseExisting` / `ClearExisting` / `Set`) off-thread,
    /// dispatching the returned `GoalCommand` as a turn on harnesses that use slash-command goals.
    pub fn mutate_goal_async(
        &self,
        project_id: String,
        chat_id: String,
        session_id: String,
        action: GoalAction,
    ) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            let res: AppResult<()> = (|| {
                let pid = SageProjectId::parse(&project_id).map_err(bad_req)?;
                let cid = SageChatId::parse(&chat_id).map_err(bad_req)?;
                let sid = SageAgentSessionId::parse(&session_id).map_err(bad_req)?;
                let page = rt
                    .inner
                    .acp
                    .load_chat_page(pid.clone(), cid.clone(), None)
                    .map_err(bad_req)?;
                let session = page
                    .sessions
                    .as_slice()
                    .iter()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| bad_req("Session not found."))?;
                let epoch = session
                    .runtime_epoch
                    .ok_or_else(|| bad_req("Session not active."))?;
                let binding = session.binding_id.clone();
                let owner = RuntimeOwner {
                    project_id: pid,
                    chat_id: cid,
                    session_id: sid,
                    runtime_epoch: epoch,
                };
                if let Some(goal_cmd) = rt
                    .inner
                    .acp
                    .mutate_goal(owner.clone(), action)
                    .map_err(|e| bad_req(format!("Goal update failed: {e}")))?
                {
                    let prompt = Self::build_goal_command_prompt(&goal_cmd)?;
                    let generation = ProjectGeneration::new(1).map_err(bad_req)?;
                    let intent = HostPromptIntent {
                        command: PrepareTurnCommand {
                            project_id: owner.project_id,
                            project_generation: generation,
                            chat_id: owner.chat_id,
                            session_id: owner.session_id,
                            runtime_epoch: owner.runtime_epoch,
                            expected_projection_revision: page.projection_revision,
                            client_intent_id: ClientIntentId::new(),
                            prompt,
                            now_millis: sage_core::time::now_millis(),
                        },
                        access_mode: SessionAccessMode::Ask,
                    };
                    rt.inner
                        .acp
                        .dispatch_session_turn(&binding, intent)
                        .map_err(|e| {
                            AppError::InvalidRequest(format!("Goal command dispatch failed: {e:?}"))
                        })?;
                }
                Ok(())
            })();
            match res {
                Ok(()) => rt.emit(BackendEvent::ProjectionChanged {
                    project_id,
                    chat_id,
                }),
                Err(err) => rt.emit(BackendEvent::Toast {
                    message: err.to_string(),
                    is_error: true,
                }),
            }
        });
    }
}

//! ACP harness session lifecycle, prompt dispatch, cancel, and permission operations.

use sage_acp_core::{CommandMark, CommandSource, Prompt};
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostCancelIntent, HostPromptIntent};
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{
    AcpChatPage, ActivateSessionCommand, PrepareTurnCommand, StartSessionCommand,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::ModelOption;

use super::model_discovery::{DirectProjectRoots, SendPromptRequest};
use super::session_lifecycle::{SessionReusePlan, apply_session_model, plan_session_reuse};
use super::turn_ops::{build_session_prompt, parse_slash_goal_action};
use super::{BackendEvent, BackendRuntime};

impl BackendRuntime {
    pub fn models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner.harnesses.models(harness_id).unwrap_or_default()
    }

    /// Non-probing cached/known model lookup safe on the UI thread (0ms stall).
    pub fn known_models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner
            .harnesses
            .known_models(harness_id)
            .unwrap_or_default()
    }

    pub fn load_chat_page(&self, project_id: &str, chat_id: &str) -> AppResult<AcpChatPage> {
        let project = SageProjectId::parse(project_id)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        let chat =
            SageChatId::parse(chat_id).map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        self.inner
            .acp
            .load_chat_page(project, chat, None)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))
    }

    /// Starts (if needed), activates, and dispatches a live user prompt turn to the selected harness.
    pub fn send_prompt_async(&self, req: SendPromptRequest) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            if let Err(err) = rt.send_prompt_inner(&req).await {
                tracing::warn!(
                    project_id = %req.project_id,
                    chat_id = %req.chat_id,
                    binding_id = %req.binding_id,
                    %err,
                    "send_prompt_inner failed"
                );
                rt.emit(BackendEvent::SendFailed {
                    chat_id: req.chat_id,
                    prompt: req.prompt_text,
                    error: format!("Send failed: {err}"),
                });
            } else {
                rt.emit(BackendEvent::ProjectionChanged {
                    project_id: req.project_id,
                    chat_id: req.chat_id,
                });
            }
        });
    }

    pub fn cancel_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        binding_id: &str,
    ) -> AppResult<()> {
        let project_id = SageProjectId::parse(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let chat_id =
            SageChatId::parse(chat_id).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let session_id = SageAgentSessionId::parse(session_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let page = self
            .inner
            .acp
            .load_chat_page(project_id.clone(), chat_id.clone(), None)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let runtime_epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == session_id)
            .and_then(|s| s.runtime_epoch)
            .ok_or_else(|| {
                AppError::InvalidRequest("Session has no active runtime epoch to cancel.".into())
            })?;
        let owner = RuntimeOwner {
            project_id,
            chat_id,
            session_id,
            runtime_epoch,
        };
        let intent = HostCancelIntent {
            owner,
            turn_id: SageTurnId::parse(turn_id)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?,
            client_intent_id: ClientIntentId::new(),
            now_millis: sage_core::time::now_millis(),
        };
        let binding = BindingId::new("bindingId", binding_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.inner
            .acp
            .dispatch_session_cancel(&binding, intent)
            .map(|_| ())
            .map_err(|_| AppError::InvalidRequest("cancel failed".into()))
    }

    pub fn resolve_permission(&self, intent: PermissionDecisionIntent) -> AppResult<()> {
        self.inner
            .acp
            .resolve_permission_decision(intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("permission failed: {e:?}")))
    }

    async fn send_prompt_inner(&self, req: &SendPromptRequest) -> AppResult<()> {
        let proj_id = SageProjectId::parse(&req.project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let chat_typed =
            SageChatId::parse(&req.chat_id).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let binding = BindingId::new("bindingId", &req.binding_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let generation =
            ProjectGeneration::new(1).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let roots = DirectProjectRoots {
            project_id: proj_id.clone(),
            generation,
        };
        let admitted = self.resolve_binding_or_heal(&binding).await?;
        let project_root = admitted
            .project_root(&self.inner.database, &roots)
            .map_err(|e| AppError::InvalidRequest(format!("root admission failed: {e:?}")))?;
        let artifact_digest = admitted.identity().binding_digest_hex.to_owned();

        let mut page = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;

        let current_session = page
            .current_session_id
            .as_ref()
            .and_then(|sid| page.sessions.as_slice().iter().find(|s| &s.id == sid));
        let plan = plan_session_reuse(current_session, req.binding_id.as_str());

        let (session_id, runtime_epoch, already_hot, existing_model_id) = match plan {
            SessionReusePlan::Busy => {
                return Err(AppError::InvalidRequest(
                    "Session is currently transitioning; try again in a moment.".into(),
                ));
            }
            SessionReusePlan::ReuseHot {
                session_id,
                runtime_epoch,
                existing_model_id,
            } => (session_id, runtime_epoch, true, Some(existing_model_id)),
            SessionReusePlan::ActivateCold {
                session_id,
                runtime_epoch,
                existing_model_id,
            } => (session_id, runtime_epoch, false, Some(existing_model_id)),
            SessionReusePlan::StartNew | SessionReusePlan::SwitchHead => {
                let replace_head = matches!(plan, SessionReusePlan::SwitchHead);
                let requested_model = req
                    .model_id
                    .as_deref()
                    .filter(|m| !m.trim().is_empty())
                    .and_then(|m| ModelId::new("modelId", m).ok());
                let (parsed_model, discovered) =
                    super::model_discovery::resolve_launch_model_for_session(
                        &self.inner,
                        &roots,
                        &admitted,
                        generation,
                        &binding,
                        &project_root,
                        requested_model,
                    )
                    .await?;
                if discovered {
                    self.emit(BackendEvent::HarnessesUpdated);
                }
                let effort_choice = super::model_discovery::resolve_launch_effort_choice(
                    &self.inner,
                    &admitted,
                    &project_root,
                    parsed_model.as_ref(),
                    req.effort.as_deref(),
                )?;
                let canonical_binding = BindingId::new("bindingId", admitted.binding_id())
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                let start = StartSessionCommand {
                    project_id: proj_id.clone(),
                    chat_id: chat_typed.clone(),
                    expected_projection_revision: page.projection_revision,
                    client_intent_id: ClientIntentId::new(),
                    binding_id: canonical_binding,
                    binding_digest: String::new(),
                    harness_version: None,
                    model_id: parsed_model,
                    now_millis: sage_core::time::now_millis(),
                };
                let started = if replace_head {
                    self.inner
                        .acp
                        .switch_session(admitted, &project_root, start, true)
                        .await
                        .map_err(|e| {
                            AppError::InvalidRequest(format!("switch session failed: {e:?}"))
                        })?
                } else {
                    self.inner
                        .acp
                        .start_session(admitted, &project_root, start)
                        .await
                        .map_err(|e| {
                            AppError::InvalidRequest(format!("start session failed: {e:?}"))
                        })?
                };
                if let Some(choice) = effort_choice
                    && !self.inner.acp.remember_start_choice(
                        &started.session_id,
                        &choice.choice,
                        &choice.offered,
                    )
                {
                    return Err(AppError::InvalidRequest(
                        "The chosen thinking level could not be kept. Send again.".into(),
                    ));
                }
                page = self
                    .inner
                    .acp
                    .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                let epoch = page
                    .sessions
                    .as_slice()
                    .iter()
                    .find(|s| s.id == started.session_id)
                    .and_then(|s| s.runtime_epoch.or(s.next_runtime_epoch))
                    .ok_or_else(|| {
                        AppError::InvalidRequest("New session has no activatable epoch.".into())
                    })?;
                (started.session_id, epoch, false, None)
            }
        };

        let owner = if already_hot {
            RuntimeOwner {
                project_id: proj_id.clone(),
                chat_id: chat_typed.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
            }
        } else {
            let admitted_act = self.resolve_binding_or_heal(&binding).await?;
            let activate = ActivateSessionCommand {
                project_id: proj_id.clone(),
                chat_id: chat_typed.clone(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                session_id: session_id.clone(),
                runtime_epoch,
                artifact_digest,
                now_millis: sage_core::time::now_millis(),
            };
            let activated = self
                .inner
                .acp
                .activate_session(admitted_act, activate, project_root)
                .await
                .map_err(|e| {
                    super::model_discovery::format_activation_error(self, &req.binding_id, e)
                })?;
            self.spawn_record_live_commands(
                activated.clone(),
                req.binding_id.clone(),
                req.project_id.clone(),
            );
            activated
        };

        super::model_discovery::apply_session_access_mode(
            &self.inner,
            &owner,
            &req.binding_id,
            req.access_mode,
        )
        .await?;
        if let Some(prev_model) = existing_model_id {
            apply_session_model(
                &self.inner,
                &owner,
                req.model_id.as_deref(),
                prev_model.as_deref(),
            )
            .await?;
            super::model_discovery::apply_session_effort(
                &self.inner,
                &owner,
                req.effort.as_deref(),
            )
            .await?;
        }

        let fresh = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        // Route `/goal <objective>` (or `/goal pause` / `/goal clear`) through native `mutate_goal`
        // when supported by the live session (Codex RPC or Claude/Antigravity GoalCommand).
        if let Some(goal_action) = parse_slash_goal_action(&req.prompt_text) {
            match self.inner.acp.mutate_goal(owner.clone(), goal_action) {
                Ok(None) => return Ok(()),
                Ok(Some(goal_cmd)) => {
                    let cmd_text =
                        format!("/{} {}", goal_cmd.name.as_str(), goal_cmd.input.as_str());
                    let mut prompt = Prompt::new("command", cmd_text)
                        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
                    prompt.command_revision = Some(goal_cmd.revision);
                    prompt.command = Some(CommandMark {
                        name: goal_cmd.name.as_str().to_owned(),
                        source: CommandSource::Builtin,
                    });
                    let intent = HostPromptIntent {
                        command: PrepareTurnCommand {
                            project_id: owner.project_id,
                            project_generation: generation,
                            chat_id: owner.chat_id,
                            session_id: owner.session_id,
                            runtime_epoch: owner.runtime_epoch,
                            expected_projection_revision: fresh.projection_revision,
                            client_intent_id: ClientIntentId::new(),
                            prompt,
                            now_millis: sage_core::time::now_millis(),
                        },
                        access_mode: req.access_mode,
                    };
                    self.inner
                        .acp
                        .dispatch_session_turn(&binding, intent)
                        .map_err(|_| {
                            AppError::InvalidRequest("dispatch goal turn failed".into())
                        })?;
                    return Ok(());
                }
                Err(_) => {
                    // Harness does not admit native goal RPC/command; fall through cleanly.
                }
            }
        }
        self.wait_and_record_slash_commands(
            &owner,
            &req.binding_id,
            &req.project_id,
            &req.prompt_text,
        )
        .await?;
        let prompt = build_session_prompt(
            &self.inner,
            &owner,
            &req.binding_id,
            &req.prompt_text,
            &req.images,
        )?;
        let intent = HostPromptIntent {
            command: PrepareTurnCommand {
                project_id: owner.project_id,
                project_generation: generation,
                chat_id: owner.chat_id,
                session_id: owner.session_id,
                runtime_epoch: owner.runtime_epoch,
                expected_projection_revision: fresh.projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt,
                now_millis: sage_core::time::now_millis(),
            },
            access_mode: req.access_mode,
        };
        self.inner
            .acp
            .dispatch_session_turn(&binding, intent)
            .map_err(|_| AppError::InvalidRequest("dispatch turn failed".into()))?;
        Ok(())
    }

    async fn resolve_binding_or_heal(
        &self,
        binding: &BindingId,
    ) -> AppResult<sage_acp_service::AdmittedBindingRecord<'_>> {
        if let Ok(record) = self.inner.acp.resolve_session_binding(binding) {
            return Ok(record);
        }
        let rt = self.clone();
        let _ = tokio::task::spawn_blocking(move || rt.rediscover_harnesses_blocking()).await;
        self.inner
            .acp
            .resolve_session_binding(binding)
            .map_err(|e| AppError::InvalidRequest(format!("binding unavailable: {e:?}")))
    }
}

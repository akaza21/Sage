//! ACP prompt turn delivery, session reuse/cold activation, and access mode sync.

use std::sync::atomic::{AtomicBool, Ordering};

use sage_acp_core::{CommandMark, CommandSource, Prompt};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{ClientIntentId, ProjectGeneration, SageChatId, SageProjectId};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::HostPromptIntent;
use sage_acp_service::CodexSessionError;
use sage_acp_store::PrepareTurnCommand;
use sage_core::error::{AppError, AppResult};

use crate::acp_config::{apply_session_access_mode, apply_session_effort, apply_session_model};
use crate::acp_ops::SendPromptRequest;
use crate::acp_prompts::{build_session_prompt, parse_slash_goal_action};
use crate::acp_session::{
    ColdActivateError, ColdActivateRequest, DirectProjectRoots, SessionReusePlan,
    format_activation_error, invalid_request as invalid, plan_page_session_reuse,
};
use crate::acp_turn_access::{keep_chat_access_choice, record_delivery, record_turn_access};
use crate::local_engine::LocalHostEngine;

const SESSION_TRANSITION_POLLS: usize = 600;

impl LocalHostEngine {
    pub(crate) async fn send_prompt_with_intent(
        &self,
        req: &SendPromptRequest,
        explicit_intent_id: Option<ClientIntentId>,
        cancelled: &AtomicBool,
    ) -> AppResult<()> {
        self.sync_active_project_to_acp();
        let proj_id = SageProjectId::parse(&req.project_id).map_err(invalid)?;
        let chat_typed = SageChatId::parse(&req.chat_id).map_err(invalid)?;
        if let Err(err) = sage_acp_store::clear_own_notices(self.database(), &chat_typed) {
            tracing::warn!(%err, "earlier notices stay in the chat");
        }
        self.wait_until_sendable(&proj_id, &chat_typed).await;
        let binding = BindingId::new("bindingId", &req.binding_id).map_err(invalid)?;
        let generation = ProjectGeneration::new(1).map_err(invalid)?;
        let roots = DirectProjectRoots {
            project_id: proj_id.clone(),
            generation,
        };
        let admitted = self.resolve_binding_or_heal(&binding).await?;
        record_turn_access(self, req, admitted.binding_id());
        let project_root = admitted
            .project_root(self.database(), &roots)
            .map_err(|e| {
                tracing::warn!(raw_error = ?e, "project root admission failed");
                AppError::InvalidRequest(
                    "Project folder is unavailable. Reopen the project and try again.".into(),
                )
            })?;
        let mut admitted = Some(admitted);

        let mut page = self.load_page_after_recovery(&proj_id, &chat_typed)?;
        let mut plan = plan_page_session_reuse(&page, &req.binding_id);
        for _ in 0..SESSION_TRANSITION_POLLS {
            if plan != SessionReusePlan::Busy {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            page = self.load_page_after_recovery(&proj_id, &chat_typed)?;
            plan = plan_page_session_reuse(&page, &req.binding_id);
        }

        let (session_id, runtime_epoch, already_hot, mut existing_model_id) = match plan {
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
                let Some(admitted) = admitted.take() else {
                    return Err(AppError::InvalidRequest(
                        "Binding admission unavailable.".into(),
                    ));
                };
                let replace_head = matches!(plan, SessionReusePlan::SwitchHead);
                let (session_id, epoch);
                (page, session_id, epoch) = self
                    .start_new_session(req, admitted, &roots, &project_root, page, replace_head)
                    .await?;
                (session_id, epoch, false, None)
            }
        };

        let (owner, record_commands) = if already_hot {
            let prev = RuntimeOwner {
                project_id: proj_id.clone(),
                chat_id: chat_typed.clone(),
                session_id: session_id.clone(),
                runtime_epoch,
            };
            let live = self
                .inner
                .acp
                .ensure_access_mode_runtime(
                    &binding,
                    prev.clone(),
                    generation,
                    req.access_mode,
                    Some(project_root),
                )
                .await
                .map_err(|e| {
                    tracing::warn!(raw_error = ?e, "recycle_access failed");
                    AppError::InvalidRequest(e.user_message())
                })?;
            let changed = live != prev;
            (live, changed)
        } else {
            let want_full_access = req.access_mode == SessionAccessMode::FullAccess;
            let unstarted_fork = page.forked_from.is_some() && page.turns.as_slice().is_empty();
            let activated = match self
                .activate_cold_session(ColdActivateRequest {
                    binding: &binding,
                    admitted,
                    project_id: &proj_id,
                    chat_id: &chat_typed,
                    projection_revision: page.projection_revision,
                    session_id: &session_id,
                    runtime_epoch,
                    want_full_access,
                })
                .await
            {
                Ok(owner) => owner,
                Err(ColdActivateError::Session(first_err))
                    if unstarted_fork
                        && !matches!(first_err, CodexSessionError::SignInRequired) =>
                {
                    let retried = self
                        .retry_unstarted_fork_activation(
                            &binding,
                            &proj_id,
                            &chat_typed,
                            &session_id,
                            want_full_access,
                        )
                        .await;
                    match retried {
                        Err(_) if !first_err.is_session_resume_failure() => {
                            return Err(format_activation_error(self, &req.binding_id, first_err));
                        }
                        retried => retried?,
                    }
                }
                Err(ColdActivateError::Session(e)) if e.is_session_resume_failure() => {
                    existing_model_id = None;
                    self.continue_in_new_session(req, &binding, &roots, &project_root, page)
                        .await?
                }
                Err(ColdActivateError::Session(e)) => {
                    return Err(format_activation_error(self, &req.binding_id, e));
                }
                Err(ColdActivateError::Setup(e)) => return Err(e),
            };
            (activated, true)
        };
        if record_commands {
            self.warn_if_messages_forgotten(req, &owner);
            self.spawn_record_live_commands(
                owner.clone(),
                req.binding_id.clone(),
                req.project_id.clone(),
            );
        }

        keep_chat_access_choice(self, &owner, &req.binding_id, req.access_mode);
        apply_session_access_mode(&self.inner, &owner, &req.binding_id, req.access_mode).await?;
        if let Some(prev_model) = existing_model_id {
            apply_session_model(
                &self.inner,
                &owner,
                req.model_id.as_deref(),
                prev_model.as_deref(),
            )
            .await?;
            if !apply_session_effort(&self.inner, &owner, req.effort.as_deref()).await? {
                self.warn_effort_not_applied(req, &owner);
            }
        }

        let fresh = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(invalid)?;
        let client_intent_id = explicit_intent_id.unwrap_or_default();
        let send = |prompt, stage: &'static str| -> AppResult<()> {
            self.settings()
                .record_turn_access(client_intent_id.as_str(), req.access_mode)?;
            let intent = HostPromptIntent {
                command: PrepareTurnCommand {
                    project_id: owner.project_id.clone(),
                    project_generation: generation,
                    chat_id: owner.chat_id.clone(),
                    session_id: owner.session_id.clone(),
                    runtime_epoch: owner.runtime_epoch,
                    expected_projection_revision: fresh.projection_revision,
                    client_intent_id: client_intent_id.clone(),
                    prompt,
                    now_millis: sage_core::time::now_millis(),
                },
                access_mode: req.access_mode,
            };
            self.inner
                .acp
                .dispatch_session_turn(&binding, intent)
                .map_err(|e| {
                    tracing::warn!(stage, raw_error = ?e, "ACP turn dispatch failed");
                    AppError::InvalidRequest(e.error.user_message())
                })?;
            record_delivery(self, req);
            Ok(())
        };
        if let Some(goal_action) = parse_slash_goal_action(&req.prompt_text) {
            match self.inner.acp.mutate_goal(owner.clone(), goal_action) {
                Ok(None) => return Ok(()),
                Ok(Some(goal_cmd)) => {
                    let cmd_text =
                        format!("/{} {}", goal_cmd.name.as_str(), goal_cmd.input.as_str());
                    let mut prompt = Prompt::new("command", cmd_text).map_err(invalid)?;
                    prompt.command_revision = Some(goal_cmd.revision);
                    prompt.command = Some(CommandMark {
                        name: goal_cmd.name.as_str().to_owned(),
                        source: CommandSource::Builtin,
                    });
                    return send(prompt, "dispatch_goal_turn");
                }
                Err(_) => {}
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
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        send(prompt, "dispatch_turn")
    }
}

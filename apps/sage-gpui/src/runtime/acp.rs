//! ACP harness session lifecycle, prompt dispatch, cancel, and permission operations.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sage_acp_core::{CommandMark, CommandSource, Prompt};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{ClientIntentId, ProjectGeneration, SageChatId, SageProjectId};
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::HostPromptIntent;
use sage_acp_store::{AcpChatPage, PrepareTurnCommand, StartSessionCommand};
use sage_core::error::{AppError, AppResult};

use super::model_discovery::{
    DirectProjectRoots, SaveFirst, SendPromptRequest, apply_session_access_mode,
    apply_session_effort, format_activation_error, resolve_launch_effort_choice,
    resolve_launch_model_for_session,
};
use super::session_lifecycle::{
    ColdActivateError, ColdActivateRequest, SessionReusePlan, apply_session_model,
    invalid_request as invalid, plan_session_reuse,
};
use super::turn_access::{record_turn_access, sync_session_access_choice};
use super::turn_ops::{build_session_prompt, parse_slash_goal_action};
use super::{BackendEvent, BackendRuntime};

#[path = "pending_send_cancel.rs"]
mod cancel_reg;

impl BackendRuntime {
    pub fn load_chat_page(&self, project_id: &str, chat_id: &str) -> AppResult<AcpChatPage> {
        self.load_chat_page_with_cursor(project_id, chat_id, None)
    }

    pub fn load_chat_page_with_cursor(
        &self,
        project_id: &str,
        chat_id: &str,
        cursor: Option<sage_acp_store::TurnPageCursor>,
    ) -> AppResult<AcpChatPage> {
        let project = SageProjectId::parse(project_id).map_err(invalid)?;
        let chat = SageChatId::parse(chat_id).map_err(invalid)?;
        let mut page = self
            .inner
            .acp
            .load_chat_page(project.clone(), chat, cursor.clone())
            .map_err(invalid)?;
        if page.next_cursor.is_none() {
            self.append_inherited_fork_turns(&project, &mut page);
        }
        Ok(page)
    }

    /// Cancels an in-flight cold-start `send_prompt_async` task for `chat_id` if one is running.
    pub fn cancel_pending_send(&self, chat_id: &str) -> bool {
        cancel_reg::cancel_in_flight_send(Arc::as_ptr(&self.inner) as usize, chat_id)
    }

    pub fn is_send_in_flight(&self, chat_id: &str) -> bool {
        cancel_reg::is_send_in_flight(Arc::as_ptr(&self.inner) as usize, chat_id)
    }

    /// Starts (if needed), activates, and dispatches a live user prompt turn to the selected harness.
    pub fn send_prompt_async(&self, req: SendPromptRequest, save_first: SaveFirst) {
        let rt = self.clone();
        let rt_ptr = Arc::as_ptr(&self.inner) as usize;
        let chat_id = req.chat_id.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_task = Arc::clone(&cancelled);
        let guard_cid = chat_id.clone();
        let handle = self.inner.tokio.spawn(async move {
            let guard =
                cancel_reg::InFlightSendGuard::new(rt_ptr, guard_cid, Arc::clone(&cancel_task));
            let _ = tokio::task::spawn_blocking(save_first).await;
            if cancel_task.load(Ordering::Acquire) {
                return;
            }
            let sent = rt.send_prompt_with_intent(&req, None, &cancel_task).await;
            drop(guard);
            if let Err(err) = sent {
                if cancel_task.load(Ordering::Acquire) {
                    return;
                }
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
                    error: format!("Send failed: {}", err.public_message()),
                });
            } else if !cancel_task.load(Ordering::Acquire) {
                rt.emit(BackendEvent::ProjectionChanged {
                    project_id: req.project_id,
                    chat_id: req.chat_id,
                });
            }
        });
        cancel_reg::register_in_flight_send(rt_ptr, chat_id, cancelled, handle.abort_handle());
    }

    pub(super) async fn send_prompt_with_intent(
        &self,
        req: &SendPromptRequest,
        explicit_intent_id: Option<ClientIntentId>,
        cancelled: &AtomicBool,
    ) -> AppResult<()> {
        self.sync_active_project_to_acp();
        let proj_id = SageProjectId::parse(&req.project_id).map_err(invalid)?;
        let chat_typed = SageChatId::parse(&req.chat_id).map_err(invalid)?;
        let binding = BindingId::new("bindingId", &req.binding_id).map_err(invalid)?;
        let generation = ProjectGeneration::new(1).map_err(invalid)?;
        let roots = DirectProjectRoots {
            project_id: proj_id.clone(),
            generation,
        };
        let admitted = self.resolve_binding_or_heal(&binding).await?;
        record_turn_access(self, req, admitted.binding_id());
        let project_root = admitted
            .project_root(&self.inner.database, &roots)
            .map_err(|e| {
                tracing::warn!(raw_error = ?e, "project root admission failed");
                AppError::InvalidRequest(
                    "Project folder is unavailable. Reopen the project and try again.".into(),
                )
            })?;
        let mut admitted = Some(admitted);

        let mut page = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(invalid)?;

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
                let Some(admitted) = admitted.take() else {
                    return Err(AppError::InvalidRequest(
                        "Binding admission unavailable.".into(),
                    ));
                };
                let replace_head = matches!(plan, SessionReusePlan::SwitchHead);
                let requested_model = req
                    .model_id
                    .as_deref()
                    .filter(|m| !m.trim().is_empty())
                    .and_then(|m| ModelId::new("modelId", m).ok());
                let effort_requested = req.effort.as_deref().is_some_and(|e| !e.trim().is_empty());
                let (parsed_model, discovered) = resolve_launch_model_for_session(
                    &self.inner,
                    &roots,
                    &admitted,
                    &binding,
                    &project_root,
                    requested_model,
                    effort_requested,
                )
                .await?;
                if discovered
                    && let Some(models) = admitted.launch_models(false)
                    && let Some(hid) = self
                        .harness_definitions()
                        .into_iter()
                        .find(|h| h.binding_id.as_deref() == Some(admitted.binding_id()))
                        .map(|h| h.id)
                {
                    let _ = self.inner.settings.remember_harness_models(
                        &hid,
                        &models,
                        sage_core::time::now_millis(),
                    );
                    self.emit(BackendEvent::HarnessModelsReady {
                        harness_id: hid,
                        models,
                    });
                }
                let effort_choice = resolve_launch_effort_choice(
                    &self.inner,
                    &admitted,
                    &project_root,
                    parsed_model.as_ref(),
                    req.effort.as_deref(),
                )?;
                let canonical_binding =
                    BindingId::new("bindingId", admitted.binding_id()).map_err(invalid)?;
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
                let started_res = if replace_head {
                    self.inner
                        .acp
                        .switch_session(admitted, &project_root, start, true)
                        .await
                } else {
                    self.inner
                        .acp
                        .start_session(admitted, &project_root, start)
                        .await
                };
                let started = started_res.map_err(|e| {
                    tracing::warn!(replace_head, raw_error = ?e, "session start/switch failed");
                    AppError::InvalidRequest(e.user_message())
                })?;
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
                    .map_err(invalid)?;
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
            let unstarted_fork = page.forked_from.is_some()
                && page
                    .turns
                    .as_slice()
                    .iter()
                    .all(|t| t.session_id != session_id);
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
                    if unstarted_fork && first_err.is_session_resume_failure() =>
                {
                    tracing::info!(chat_id = %req.chat_id, ?first_err, "lazy re-fork from lineage");
                    self.retry_unstarted_fork_activation(
                        &binding,
                        &proj_id,
                        &chat_typed,
                        &session_id,
                        want_full_access,
                    )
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
            self.spawn_record_live_commands(
                owner.clone(),
                req.binding_id.clone(),
                req.project_id.clone(),
            );
        }

        sync_session_access_choice(self, owner.session_id.as_str(), req.access_mode);
        apply_session_access_mode(&self.inner, &owner, &req.binding_id, req.access_mode).await?;
        if let Some(prev_model) = existing_model_id {
            apply_session_model(
                &self.inner,
                &owner,
                req.model_id.as_deref(),
                prev_model.as_deref(),
            )
            .await?;
            apply_session_effort(&self.inner, &owner, req.effort.as_deref()).await?;
        }

        let fresh = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(invalid)?;
        let send = |prompt, stage: &'static str| -> AppResult<()> {
            let intent = HostPromptIntent {
                command: PrepareTurnCommand {
                    project_id: owner.project_id.clone(),
                    project_generation: generation,
                    chat_id: owner.chat_id.clone(),
                    session_id: owner.session_id.clone(),
                    runtime_epoch: owner.runtime_epoch,
                    expected_projection_revision: fresh.projection_revision,
                    client_intent_id: explicit_intent_id.clone().unwrap_or_default(),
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
            Ok(())
        };
        // Route `/goal <objective>` (or `/goal pause` / `/goal clear`) through native `mutate_goal`
        // when supported by the live session (Codex RPC or Claude/Antigravity GoalCommand).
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

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::sync::lock;
use sage_workbench_store::{
    CreateSubthreadInput, CreateSubthreadOutcome, DelegatedSubthreadSummary, DelegationRequest,
    DelegationToolKind, WaitReason, WakeMode, WorkspaceMode, chat_turn_snapshot,
    create_delegated_subthread, get_delegated_subthread,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use super::port::ServiceAgentsPort;
use super::runner::find_harness;
use super::spawn_approval::map_store_error;
use super::wire::{
    CancelArgs, CancelResult, DelegationError, DelegationErrorCode, DeliveryReceipt, MessageArgs,
    MessageResult, SPAWN_NEXT_GUIDANCE, SpawnArgs, SpawnResult, SubthreadView, args_sha256,
    validate_client_request_id, validate_prompt, validate_role, validate_title,
};

fn read_replay<T: DeserializeOwned>(stored: &str) -> Result<T, DelegationError> {
    serde_json::from_str::<Map<String, Value>>(stored)
        .and_then(|mut result| {
            result.insert("replayed".into(), true.into());
            serde_json::from_value(result.into())
        })
        .map_err(|_| DelegationError::internal("Corrupt replay cache"))
}

impl ServiceAgentsPort {
    pub(super) fn spawn(&self, args: SpawnArgs) -> Result<SpawnResult, DelegationError> {
        let project_id = self.owner.project_id.as_str();
        let parent_chat_id = self.owner.chat_id.as_str();
        if let Some(ref req_id) = args.client_request_id {
            validate_client_request_id(req_id)?;
        }
        validate_title(&args.title)?;
        validate_prompt(&args.prompt)?;
        let role = validate_role(args.role.as_deref())?;
        let workspace_mode = match args.workspace_mode.as_deref() {
            None => WorkspaceMode::ReadOnly,
            Some(raw) => WorkspaceMode::parse(raw)
                .ok_or_else(|| DelegationError::unknown("workspaceMode", raw))?,
        };
        if workspace_mode == WorkspaceMode::Worktree {
            return Err(DelegationError::new(
                DelegationErrorCode::WorktreeUnavailable,
                "Worktree workspace mode is unavailable.",
            ));
        }
        let wake_mode = match args.wake.as_deref() {
            None => WakeMode::Always,
            Some(raw) => {
                WakeMode::parse(raw).ok_or_else(|| DelegationError::unknown("wake", raw))?
            }
        };
        let requested_access = args
            .access_mode
            .as_deref()
            .map(|raw| {
                SessionAccessMode::parse(raw)
                    .ok_or_else(|| DelegationError::unknown("accessMode", raw))
            })
            .transpose()?;
        let clamped_access = super::clamp_access_mode(self.current_access_mode(), requested_access);
        let snap = chat_turn_snapshot(&self.database, project_id, parent_chat_id)
            .map_err(DelegationError::store_read)?;
        let target_harness_id = args
            .harness_id
            .clone()
            .or(snap.session_binding_id)
            .ok_or_else(|| {
                DelegationError::new(
                    DelegationErrorCode::HarnessNotAdmitted,
                    "No admitted harness specified or attached to parent.",
                )
            })?;
        let harnesses = self.supervisor.harnesses();
        let harness = find_harness(&harnesses, Some(&target_harness_id)).ok_or_else(|| {
            DelegationError::new(
                DelegationErrorCode::HarnessNotAdmitted,
                format!("Harness '{target_harness_id}' is not admitted."),
            )
        })?;
        if !sage_acp_core::child_can_use(&target_harness_id, clamped_access) {
            return Err(DelegationError::invalid_arguments(format!(
                "A Codex child agent can't use accessMode '{}'. Use 'readOnly', 'ask' or 'workspaceWrite'.",
                clamped_access.as_str()
            )));
        }
        let target_model_id = args
            .model_id
            .as_deref()
            .or(harness.default_model_id.as_deref());
        if let Some(model_id) = target_model_id {
            let model = harness.model(target_model_id).ok_or_else(|| {
                DelegationError::new(
                    DelegationErrorCode::ModelUnavailable,
                    format!("Model '{model_id}' is unavailable on harness '{target_harness_id}'."),
                )
            })?;
            if let Some(effort) = &args.effort
                && !model.efforts.is_empty()
                && !model.efforts.contains(effort)
            {
                return Err(DelegationError::invalid_arguments(format!(
                    "Effort '{effort}' is not supported by model '{model_id}'"
                )));
            }
        }

        let wait_reason = self
            .supervisor
            .spawn_approval
            .requires_approval(project_id, parent_chat_id, workspace_mode, clamped_access)
            .then_some(WaitReason::SpawnApproval);
        let spawned = |child: DelegatedSubthreadSummary| SpawnResult {
            replayed: false,
            subthread: self.supervisor.view(child, &harnesses),
            next: SPAWN_NEXT_GUIDANCE.into(),
        };
        let outcome = create_delegated_subthread(
            &self.database,
            CreateSubthreadInput {
                project_id,
                parent_chat_id,
                parent_turn_id: snap.latest_turn_id.as_deref(),
                title: &args.title,
                initial_prompt: &args.prompt,
                role,
                binding_id: Some(&target_harness_id),
                model_id: target_model_id,
                effort: args.effort.as_deref(),
                access_mode: clamped_access.as_str(),
                workspace_mode,
                wake_mode,
                wait_reason,
                client_request: args
                    .client_request_id
                    .as_deref()
                    .map(|id| (id, args_sha256(&args))),
            },
            |created| serde_json::to_string(&spawned(created.clone())).unwrap_or_default(),
        )
        .map_err(map_store_error)?;
        let created = match outcome {
            CreateSubthreadOutcome::Replayed(stored) => return read_replay(&stored),
            CreateSubthreadOutcome::Created(created) => *created,
        };
        if wait_reason.is_some() {
            self.supervisor
                .notify_parent_ui_change(project_id, parent_chat_id);
        } else {
            self.supervisor.dispatch_queued(
                project_id.to_owned(),
                created.child_chat_id.clone(),
                args.prompt,
                clamped_access,
            );
        }
        Ok(spawned(created))
    }

    pub(super) fn message(&self, args: MessageArgs) -> Result<MessageResult, DelegationError> {
        let request_id = args.client_request_id.as_deref();
        if let Some(id) = request_id {
            validate_client_request_id(id)?;
        }
        validate_prompt(&args.prompt)?;
        self.once(DelegationToolKind::Send, request_id, &args, || {
            let receipt = self.tokio_handle.block_on(self.supervisor.send_message(
                self.owner.project_id.as_str().to_owned(),
                self.owner.chat_id.as_str().to_owned(),
                args.subthread_id.clone(),
                args.prompt.clone(),
                args.delivery.clone().unwrap_or_else(|| "auto".into()),
            ))?;
            Ok(MessageResult {
                replayed: false,
                subthread: self.child_view(&args.subthread_id)?,
                receipt: DeliveryReceipt {
                    receipt_id: receipt.receipt_id,
                    mode: receipt.mode.as_str().into(),
                    queue_position: receipt.queue_position,
                },
            })
        })
    }

    pub(super) fn cancel(&self, args: CancelArgs) -> Result<CancelResult, DelegationError> {
        let request_id = args.client_request_id.as_deref();
        if let Some(id) = request_id {
            validate_client_request_id(id)?;
        }
        self.once(DelegationToolKind::Cancel, request_id, &args, || {
            let (already_settled, cancelled) =
                self.tokio_handle
                    .block_on(self.supervisor.cancel_subthread(
                        self.owner.project_id.as_str().to_owned(),
                        self.owner.chat_id.as_str().to_owned(),
                        args.subthread_id.clone(),
                        args.cascade.unwrap_or(true),
                        "parentCancelled".into(),
                        false,
                    ))?;
            Ok(CancelResult {
                replayed: false,
                already_settled,
                cancelled,
                subthread: self.child_view(&args.subthread_id)?,
            })
        })
    }

    fn child_view(&self, child_chat_id: &str) -> Result<SubthreadView, DelegationError> {
        let project_id = self.owner.project_id.as_str();
        let child = get_delegated_subthread(&self.database, project_id, child_chat_id)
            .map_err(DelegationError::store_read)?
            .ok_or_else(DelegationError::not_found)?;
        Ok(self.supervisor.view(child, &self.supervisor.harnesses()))
    }

    fn once<T: Serialize + DeserializeOwned>(
        &self,
        tool: DelegationToolKind,
        client_request_id: Option<&str>,
        args: &impl Serialize,
        run: impl FnOnce() -> Result<T, DelegationError>,
    ) -> Result<T, DelegationError> {
        let Some(client_request_id) = client_request_id else {
            return run();
        };
        let request = DelegationRequest {
            project_id: self.owner.project_id.as_str(),
            parent_chat_id: self.owner.chat_id.as_str(),
            tool,
            client_request_id,
            args_sha256: args_sha256(args),
        };
        let _guard = lock(&self.idempotency_lock);
        if let Some(stored) = request
            .recorded_result(&self.database)
            .map_err(map_store_error)?
        {
            return read_replay(&stored);
        }
        let result = run()?;
        let encoded = serde_json::to_string(&result).unwrap_or_default();
        let _ = request.record(&self.database, &encoded);
        Ok(result)
    }
}

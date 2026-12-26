use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::sync::lock;
use sage_workbench_store::{
    CreateSubthreadInput, CreateSubthreadOutcome, DelegatedSubthreadSummary, DelegationRequest,
    DelegationToolKind, WaitReason, WakeMode, WorkspaceMode, chat_turn_snapshot,
    create_delegated_subthread, get_delegated_subthread,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::port::ServiceAgentsPort;
use super::runner::find_harness;
use super::wire::{
    CancelArgs, DelegationError, DelegationErrorCode, MessageArgs, SpawnArgs, SubthreadView,
    choice, require, validate_request,
};

const SPAWN_NEXT_GUIDANCE: &str = "Completion wakes this chat. Do not call sage_wait_subthread unless this turn needs the result now; never poll.";
const ROLES: [&str; 6] = [
    "implementation",
    "research",
    "review",
    "design",
    "test",
    "general",
];

fn args_sha256(args: &impl Serialize) -> [u8; 32] {
    Sha256::digest(serde_json::to_vec(args).unwrap_or_default()).into()
}

fn read_replay(stored: &str) -> Result<Value, DelegationError> {
    let mut result: Map<String, Value> = serde_json::from_str(stored)
        .map_err(|_| DelegationError::internal("Corrupt replay cache"))?;
    result.insert("replayed".into(), true.into());
    Ok(result.into())
}

impl ServiceAgentsPort {
    pub(super) fn spawn(&self, args: SpawnArgs) -> Result<Value, DelegationError> {
        use DelegationErrorCode as Code;
        let (project_id, parent_chat_id) = self.keys();
        let request_id = args.client_request_id.as_deref();
        validate_request(request_id, Some(&args.title), Some(&args.prompt))?;
        let role = args.role.as_deref().unwrap_or("general");
        require(ROLES.contains(&role), format!("Unsupported role '{role}'"))?;
        let workspace_mode = args.workspace_mode.as_deref();
        let workspace_mode = choice("workspaceMode", workspace_mode, WorkspaceMode::parse)?
            .unwrap_or(WorkspaceMode::ReadOnly);
        if workspace_mode == WorkspaceMode::Worktree {
            let refused = "Worktree workspace mode is unavailable.";
            return Err(DelegationError::new(Code::WorktreeUnavailable, refused));
        }
        let wake_mode =
            choice("wake", args.wake.as_deref(), WakeMode::parse)?.unwrap_or(WakeMode::Always);
        let access_mode = args.access_mode.as_deref();
        let access_mode = choice("accessMode", access_mode, SessionAccessMode::parse)?
            .unwrap_or(SessionAccessMode::ReadOnly);
        let access_mode = super::clamp_access_mode((self.caller_access_mode)(), access_mode);
        let snapshot = chat_turn_snapshot(&self.database, project_id, parent_chat_id)?;
        let not_admitted = |message| DelegationError::new(Code::HarnessNotAdmitted, message);
        let harness_id = args
            .harness_id
            .clone()
            .or(snapshot.session_binding_id)
            .ok_or_else(|| {
                not_admitted("No admitted harness specified or attached to parent.".into())
            })?;
        let harnesses = self.supervisor.harnesses();
        let harness = find_harness(&harnesses, Some(&harness_id))
            .ok_or_else(|| not_admitted(format!("Harness '{harness_id}' is not admitted.")))?;
        require(
            sage_acp_core::child_can_use(&harness_id, access_mode),
            format!(
                "A Codex child agent can't use accessMode '{}'. Use 'readOnly', 'ask' or 'workspaceWrite'.",
                access_mode.as_str()
            ),
        )?;
        let model_id = args
            .model_id
            .as_deref()
            .or(harness.default_model_id.as_deref());
        if let Some(model_id) = model_id {
            let model = harness.model(Some(model_id)).ok_or_else(|| {
                DelegationError::new(
                    Code::ModelUnavailable,
                    format!("Model '{model_id}' is unavailable on harness '{harness_id}'."),
                )
            })?;
            if let Some(effort) = &args.effort {
                require(
                    model.efforts.is_empty() || model.efforts.contains(effort),
                    format!("Effort '{effort}' is not supported by model '{model_id}'"),
                )?;
            }
        }

        let policy = &self.supervisor.shared.spawn_approval;
        let wait_reason = policy
            .requires_approval(project_id, parent_chat_id, workspace_mode, access_mode)
            .then_some(WaitReason::SpawnApproval);
        let spawned = |child: &DelegatedSubthreadSummary| {
            json!({
                "replayed": false,
                "subthread": self.supervisor.view(child.clone(), &harnesses),
                "next": SPAWN_NEXT_GUIDANCE,
            })
        };
        let outcome = create_delegated_subthread(
            &self.database,
            CreateSubthreadInput {
                project_id,
                parent_chat_id,
                parent_turn_id: snapshot.latest_turn_id.as_deref(),
                title: &args.title,
                initial_prompt: &args.prompt,
                role,
                binding_id: Some(&harness_id),
                model_id,
                effort: args.effort.as_deref(),
                access_mode: access_mode.as_str(),
                workspace_mode,
                wake_mode,
                wait_reason,
                client_request: request_id.map(|id| (id, args_sha256(&args))),
            },
            |created| spawned(created).to_string(),
        )?;
        let created = match outcome {
            CreateSubthreadOutcome::Replayed(stored) => return read_replay(&stored),
            CreateSubthreadOutcome::Created(created) => created,
        };
        if wait_reason.is_some() {
            self.supervisor.refresh_parent(project_id, parent_chat_id);
        } else {
            self.supervisor.dispatch_queued(
                project_id.to_owned(),
                created.child_chat_id.clone(),
                args.prompt,
                access_mode,
            );
        }
        Ok(spawned(&created))
    }

    pub(super) fn message(&self, args: MessageArgs) -> Result<Value, DelegationError> {
        let request_id = args.client_request_id.as_deref();
        validate_request(request_id, None, Some(&args.prompt))?;
        self.once(DelegationToolKind::Send, request_id, &args, || {
            let (project, parent) = self.keys();
            let receipt = self.tokio_handle.block_on(self.supervisor.send_message(
                project.to_owned(),
                parent.to_owned(),
                args.subthread_id.clone(),
                args.prompt.clone(),
                args.delivery.clone().unwrap_or_else(|| "auto".into()),
            ))?;
            Ok(json!({
                "replayed": false,
                "subthread": self.child_view(&args.subthread_id)?,
                "receipt": receipt,
            }))
        })
    }

    pub(super) fn cancel(&self, args: CancelArgs) -> Result<Value, DelegationError> {
        let request_id = args.client_request_id.as_deref();
        validate_request(request_id, None, None)?;
        self.once(DelegationToolKind::Cancel, request_id, &args, || {
            let (project, parent) = self.keys();
            let cancelling = self.supervisor.cancel_subthread(
                project.to_owned(),
                parent.to_owned(),
                args.subthread_id.clone(),
                args.cascade.unwrap_or(true),
                "parentCancelled".into(),
                false,
            );
            let (already_settled, cancelled) = self.tokio_handle.block_on(cancelling)?;
            Ok(json!({
                "replayed": false,
                "alreadySettled": already_settled,
                "cancelled": cancelled,
                "subthread": self.child_view(&args.subthread_id)?,
            }))
        })
    }

    fn child_view(&self, child: &str) -> Result<SubthreadView, DelegationError> {
        let child = get_delegated_subthread(&self.database, self.keys().0, child)?
            .ok_or_else(DelegationError::not_found)?;
        Ok(self.supervisor.view(child, &self.supervisor.harnesses()))
    }

    fn once(
        &self,
        tool: DelegationToolKind,
        client_request_id: Option<&str>,
        args: &impl Serialize,
        run: impl FnOnce() -> Result<Value, DelegationError>,
    ) -> Result<Value, DelegationError> {
        let Some(client_request_id) = client_request_id else {
            return run();
        };
        let (project_id, parent_chat_id) = self.keys();
        let request = DelegationRequest {
            project_id,
            parent_chat_id,
            tool,
            client_request_id,
            args_sha256: args_sha256(args),
        };
        let _guard = lock(&self.idempotency_lock);
        if let Some(stored) = request.recorded_result(&self.database)? {
            return read_replay(&stored);
        }
        let result = run()?;
        let _ = request.record(&self.database, &result.to_string());
        Ok(result)
    }
}

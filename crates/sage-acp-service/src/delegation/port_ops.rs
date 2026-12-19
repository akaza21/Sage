use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_db::database::Database;
use sage_workbench_store::{
    CreateSubthreadInput, CreateSubthreadOutcome, DelegatedSubthreadSummary, DelegationStoreError,
    DelegationToolKind, DeliveryState, SubthreadState, WakeMode, WorkspaceMode, chat_turn_snapshot,
    create_delegated_subthread, get_delegated_subthread, lookup_delegation_request,
    record_delegation_request,
};
use serde_json::json;

use super::runner::AdmittedHarness;
use super::supervisor_handle::DelegationHandle;
use super::supervisor_wait::resolve_display;
use super::wire::{
    CancelArgs, CancelResult, DelegationError, DelegationErrorCode, DeliveryReceipt, MessageArgs,
    MessageResult, SPAWN_NEXT_GUIDANCE, SpawnArgs, SpawnResult, SubthreadView, args_sha256,
    summary_to_view, validate_client_request_id, validate_prompt, validate_role, validate_title,
};

pub(super) struct PortContext<'a> {
    pub database: &'a Database,
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub caller_access_mode: SessionAccessMode,
    pub supervisor: &'a DelegationHandle,
    pub tokio_handle: &'a tokio::runtime::Handle,
    pub harnesses: Vec<AdmittedHarness>,
}

impl PortContext<'_> {
    fn view_for(&self, summary: DelegatedSubthreadSummary) -> SubthreadView {
        let stalled = self.supervisor.is_stalled(&summary.child_chat_id);
        let (brand, model_name) =
            resolve_display(&summary.binding_id, &summary.model_id, &self.harnesses);
        summary_to_view(summary, brand, model_name, stalled)
    }
}

pub(super) fn spawn_subthread_impl(
    ctx: PortContext<'_>,
    args: SpawnArgs,
) -> Result<SpawnResult, DelegationError> {
    if let Some(ref req_id) = args.client_request_id {
        validate_client_request_id(req_id)?;
    }
    validate_title(&args.title)?;
    validate_prompt(&args.prompt)?;
    let role = validate_role(args.role.as_deref())?;
    let workspace_mode = match args.workspace_mode.as_deref() {
        None => WorkspaceMode::ReadOnly,
        Some(raw) => WorkspaceMode::parse(raw).ok_or_else(|| {
            DelegationError::invalid_arguments(format!("Invalid workspaceMode '{raw}'"))
        })?,
    };
    if workspace_mode == WorkspaceMode::Worktree {
        return Err(DelegationError::new(
            DelegationErrorCode::WorktreeUnavailable,
            "Worktree workspace mode is unavailable.",
        ));
    }
    let wake_mode = match args.wake.as_deref() {
        None => WakeMode::Always,
        Some(raw) => WakeMode::parse(raw)
            .ok_or_else(|| DelegationError::invalid_arguments(format!("Invalid wake '{raw}'")))?,
    };
    let requested_access = match args.access_mode.as_deref() {
        None => None,
        Some(raw) => Some(super::parse_access_mode(raw).ok_or_else(|| {
            DelegationError::invalid_arguments(format!("Invalid accessMode '{raw}'"))
        })?),
    };
    let clamped_access = super::clamp_access_mode(ctx.caller_access_mode, requested_access);
    let snap = chat_turn_snapshot(ctx.database, ctx.project_id, ctx.parent_chat_id)
        .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store read failed"))?;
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
    let harness = ctx
        .harnesses
        .iter()
        .find(|h| h.harness_id == target_harness_id)
        .ok_or_else(|| {
            DelegationError::new(
                DelegationErrorCode::HarnessNotAdmitted,
                format!("Harness '{target_harness_id}' is not admitted."),
            )
        })?;
    let target_model_id = args
        .model_id
        .clone()
        .or_else(|| harness.default_model_id.clone());
    if let Some(ref mid) = target_model_id {
        let model = harness
            .models
            .iter()
            .find(|m| &m.model_id == mid)
            .ok_or_else(|| {
                DelegationError::new(
                    DelegationErrorCode::ModelUnavailable,
                    format!("Model '{mid}' is unavailable on harness '{target_harness_id}'."),
                )
            })?;
        if let Some(ref effort) = args.effort
            && !model.efforts.is_empty()
            && !model.efforts.iter().any(|e| e == effort)
        {
            return Err(DelegationError::invalid_arguments(format!(
                "Effort '{effort}' is not supported by model '{mid}'"
            )));
        }
    }

    let digest = args_sha256(&args);
    let client_req = args.client_request_id.as_deref().map(|id| (id, digest));
    let access_wire = super::access_mode_wire(clamped_access);
    let title_owned = args.title.trim().to_owned();
    let effort_owned = args.effort.clone();
    let model_display = target_model_id.as_deref().and_then(|mid| {
        harness
            .models
            .iter()
            .find(|m| m.model_id == mid)
            .map(|m| m.display_name.clone())
    });
    let harness_brand = harness.brand;

    let outcome = create_delegated_subthread(
        ctx.database,
        CreateSubthreadInput {
            project_id: ctx.project_id,
            parent_chat_id: ctx.parent_chat_id,
            parent_turn_id: snap.latest_turn_id.as_deref(),
            title: &args.title,
            initial_prompt: &args.prompt,
            role,
            binding_id: Some(&target_harness_id),
            model_id: target_model_id.as_deref(),
            effort: args.effort.as_deref(),
            access_mode: access_wire,
            workspace_mode,
            wake_mode,
            wait_reason: None,
            client_request: client_req,
        },
        |created| {
            let initial = SpawnResult {
                replayed: false,
                subthread: summary_to_view(
                    DelegatedSubthreadSummary {
                        child_chat_id: created.child_chat_id.clone(),
                        project_id: ctx.project_id.to_owned(),
                        parent_chat_id: ctx.parent_chat_id.to_owned(),
                        root_chat_id: created.root_chat_id.clone(),
                        title: title_owned.clone(),
                        role: role.to_owned(),
                        depth: created.depth,
                        binding_id: Some(target_harness_id.clone()),
                        model_id: target_model_id.clone(),
                        requested_effort: effort_owned.clone(),
                        identity_from_session: false,
                        access_mode: access_wire.to_owned(),
                        workspace_mode: workspace_mode.as_str().to_owned(),
                        state: SubthreadState::Queued,
                        state_reason: None,
                        wait_reason: None,
                        wake_mode,
                        turn_count: 0,
                        changed_files_count: 0,
                        last_progress_at: Some(created.created_at),
                        settle_generation: 0,
                        notified_generation: 0,
                        acked_generation: 0,
                        delivery_state: DeliveryState::None,
                        created_at: created.created_at,
                        updated_at: created.created_at,
                    },
                    harness_brand,
                    model_display.clone(),
                    false,
                ),
                next: SPAWN_NEXT_GUIDANCE.into(),
            };
            serde_json::to_string(&initial).unwrap_or_default()
        },
    )
    .map_err(map_store_error)?;

    match outcome {
        CreateSubthreadOutcome::Replayed(stored_json) => {
            let mut replayed: SpawnResult = serde_json::from_str(&stored_json).map_err(|_| {
                DelegationError::new(DelegationErrorCode::Internal, "Corrupt replay cache")
            })?;
            replayed.replayed = true;
            Ok(replayed)
        }
        CreateSubthreadOutcome::Created(created) => {
            ctx.supervisor.dispatch_queued(
                ctx.project_id.to_owned(),
                created.child_chat_id.clone(),
                args.prompt,
                clamped_access,
            );
            let summary =
                get_delegated_subthread(ctx.database, ctx.project_id, &created.child_chat_id)
                    .map_err(|_| {
                        DelegationError::new(DelegationErrorCode::Internal, "Store read failed")
                    })?
                    .ok_or_else(|| {
                        DelegationError::new(DelegationErrorCode::Internal, "Created child missing")
                    })?;
            Ok(SpawnResult {
                replayed: false,
                subthread: ctx.view_for(summary),
                next: SPAWN_NEXT_GUIDANCE.into(),
            })
        }
    }
}

pub(super) fn message_subthread_impl(
    ctx: PortContext<'_>,
    args: MessageArgs,
) -> Result<MessageResult, DelegationError> {
    if let Some(ref req_id) = args.client_request_id {
        validate_client_request_id(req_id)?;
    }
    validate_prompt(&args.prompt)?;
    let digest = args_sha256(&args);
    if let Some(ref req_id) = args.client_request_id
        && let Some(stored) = lookup_delegation_request(
            ctx.database,
            ctx.project_id,
            ctx.parent_chat_id,
            DelegationToolKind::Send,
            req_id,
            digest,
        )
        .map_err(map_store_error)?
    {
        let mut replayed: MessageResult = serde_json::from_str(&stored).map_err(|_| {
            DelegationError::new(DelegationErrorCode::Internal, "Corrupt replay cache")
        })?;
        replayed.replayed = true;
        return Ok(replayed);
    }
    let delivery = args.delivery.unwrap_or_else(|| "auto".into());
    let receipt = ctx.tokio_handle.block_on(ctx.supervisor.send_message(
        ctx.project_id.to_owned(),
        ctx.parent_chat_id.to_owned(),
        args.subthread_id.clone(),
        args.prompt,
        delivery,
    ))?;
    let summary = get_delegated_subthread(ctx.database, ctx.project_id, &args.subthread_id)
        .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store read failed"))?
        .ok_or_else(|| {
            DelegationError::new(DelegationErrorCode::NotFound, "Sub-agent not found")
        })?;
    let result = MessageResult {
        replayed: false,
        subthread: ctx.view_for(summary),
        receipt: DeliveryReceipt {
            receipt_id: receipt.receipt_id,
            mode: receipt.mode.as_str().into(),
            queue_position: receipt.queue_position,
        },
    };
    if let Some(ref req_id) = args.client_request_id {
        let encoded = serde_json::to_string(&result).unwrap_or_default();
        let _ = record_delegation_request(
            ctx.database,
            ctx.project_id,
            ctx.parent_chat_id,
            DelegationToolKind::Send,
            req_id,
            digest,
            &encoded,
        );
    }
    Ok(result)
}

pub(super) fn cancel_subthread_impl(
    ctx: PortContext<'_>,
    args: CancelArgs,
) -> Result<CancelResult, DelegationError> {
    if let Some(ref req_id) = args.client_request_id {
        validate_client_request_id(req_id)?;
    }
    let digest = args_sha256(&args);
    if let Some(ref req_id) = args.client_request_id
        && let Some(stored) = lookup_delegation_request(
            ctx.database,
            ctx.project_id,
            ctx.parent_chat_id,
            DelegationToolKind::Cancel,
            req_id,
            digest,
        )
        .map_err(map_store_error)?
    {
        let mut replayed: CancelResult = serde_json::from_str(&stored).map_err(|_| {
            DelegationError::new(DelegationErrorCode::Internal, "Corrupt replay cache")
        })?;
        replayed.replayed = true;
        return Ok(replayed);
    }
    let cascade = args.cascade.unwrap_or(true);
    let (already_settled, cancelled) =
        ctx.tokio_handle.block_on(ctx.supervisor.cancel_subthread(
            ctx.project_id.to_owned(),
            ctx.parent_chat_id.to_owned(),
            args.subthread_id.clone(),
            cascade,
            "parentCancelled".into(),
            false,
        ))?;
    let summary = get_delegated_subthread(ctx.database, ctx.project_id, &args.subthread_id)
        .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store read failed"))?
        .ok_or_else(|| {
            DelegationError::new(DelegationErrorCode::NotFound, "Sub-agent not found")
        })?;
    let result = CancelResult {
        replayed: false,
        already_settled,
        cancelled,
        subthread: ctx.view_for(summary),
    };
    if let Some(ref req_id) = args.client_request_id {
        let encoded = serde_json::to_string(&result).unwrap_or_default();
        let _ = record_delegation_request(
            ctx.database,
            ctx.project_id,
            ctx.parent_chat_id,
            DelegationToolKind::Cancel,
            req_id,
            digest,
            &encoded,
        );
    }
    Ok(result)
}

pub(super) fn map_store_error(err: DelegationStoreError) -> DelegationError {
    match err {
        DelegationStoreError::ParentNotFound => {
            DelegationError::new(DelegationErrorCode::ParentNotActive, err.to_string())
        }
        DelegationStoreError::NotFound => {
            DelegationError::new(DelegationErrorCode::NotFound, err.to_string())
        }
        DelegationStoreError::CapDepth { limit } => {
            DelegationError::new(DelegationErrorCode::CapDepth, err.to_string())
                .with_details(json!({ "limit": limit }))
        }
        DelegationStoreError::CapActiveParent { limit, active } => {
            DelegationError::new(DelegationErrorCode::CapActiveParent, err.to_string())
                .with_details(json!({ "limit": limit, "active": active }))
        }
        DelegationStoreError::CapActiveGlobal { limit, active } => {
            DelegationError::new(DelegationErrorCode::CapActiveGlobal, err.to_string())
                .with_details(json!({ "limit": limit, "active": active }))
        }
        DelegationStoreError::CapLifetime { limit, total } => {
            DelegationError::new(DelegationErrorCode::CapLifetime, err.to_string())
                .with_details(json!({ "limit": limit, "total": total }))
        }
        DelegationStoreError::WriterBusy => {
            DelegationError::new(DelegationErrorCode::WriterBusy, err.to_string())
        }
        DelegationStoreError::WorktreeUnavailable => {
            DelegationError::new(DelegationErrorCode::WorktreeUnavailable, err.to_string())
        }
        DelegationStoreError::RequestIdConflict => {
            DelegationError::new(DelegationErrorCode::RequestIdConflict, err.to_string())
        }
        DelegationStoreError::CursorExpired { reset_cursor } => {
            DelegationError::new(DelegationErrorCode::CursorExpired, "Read cursor expired.")
                .with_details(json!({ "resetCursor": reset_cursor }))
        }
        DelegationStoreError::InvalidInput(msg) => DelegationError::invalid_arguments(msg),
        DelegationStoreError::Storage(_) => {
            DelegationError::new(DelegationErrorCode::Internal, "Delegation store fault.")
        }
    }
}

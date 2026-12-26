use sage_acp_store::StoreCommit;

use super::*;

pub(super) fn can_group_commit(envelope: &Envelope) -> bool {
    envelope.workspace_result.is_none()
        && matches!(
            envelope.mutations.as_slice(),
            [StoreMutation::AdapterInboundBatch(_)]
        )
        && !crate::turn_workspace::needs_terminal_capture(&envelope.mutations)
}

pub(super) fn execute_envelopes<S: AcpStore>(
    queue: &Arc<Queue>,
    store: &mut S,
    envelopes: Vec<Envelope>,
    prepare: &Arc<workspace_capture::Prepare>,
) {
    let ready: Vec<Envelope> = envelopes
        .into_iter()
        .filter_map(|envelope| begin(queue, envelope, prepare))
        .collect();
    let group: Vec<&[StoreMutation]> = ready
        .iter()
        .map(|envelope| envelope.mutations.as_slice())
        .collect();
    let results = store.commit_group(&group);
    for (envelope, result) in ready.into_iter().zip(results) {
        finish(queue, envelope, result);
    }
}

fn begin(
    queue: &Arc<Queue>,
    envelope: Envelope,
    prepare: &Arc<workspace_capture::Prepare>,
) -> Option<Envelope> {
    if now_millis() >= envelope.deadline_millis {
        workspace_capture::discard(&envelope);
        envelope
            .acknowledgement
            .complete(Err(JournalError::Deadline));
        return None;
    }
    let mut envelope = workspace_capture::defer(queue, envelope, prepare)?;
    let execute = {
        let state = lock(&queue.state);
        !state.aborted && envelope.acknowledgement.begin_execution()
    };
    if !execute {
        envelope.acknowledgement.close();
        workspace_capture::discard(&envelope);
        return None;
    }
    if let Some(Err(error)) = envelope.workspace_result.take() {
        tracing::warn!(
            ?error,
            "Workspace capture failed; committing terminal turn without evidence"
        );
        discard_rejected(&envelope, &Err(error));
    }
    Some(envelope)
}

fn finish(queue: &Queue, mut envelope: Envelope, result: Result<StoreCommit, StoreError>) {
    let store_commit_unknown = matches!(&result, Err(StoreError::CommitUnknown));
    discard_rejected(&envelope, &result);
    let caller_commit_unknown = envelope
        .acknowledgement
        .complete(result.map_err(JournalError::Store));
    if (store_commit_unknown || caller_commit_unknown)
        && let Some(reservation) = envelope.reservation.take()
    {
        lock(&queue.state).unknown_reservations.push(reservation);
    }
}

pub(super) fn discard_rejected(envelope: &Envelope, result: &Result<StoreCommit, StoreError>) {
    crate::turn_workspace::discard_rejected_staging(
        envelope.workspace_database.as_ref(),
        &envelope.mutations,
        result,
    );
}

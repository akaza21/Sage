use std::time::Instant;

use sage_acp_store::StoreCommit;

use super::*;

pub(super) fn can_group_commit(envelope: &Envelope) -> bool {
    envelope.workspace_result.is_none()
        && matches!(
            envelope.mutations.as_slice(),
            [StoreMutation::AdapterInboundBatch(_)] | [StoreMutation::SessionNotice(_)]
        )
        && !crate::turn_workspace::needs_terminal_capture(&envelope.mutations)
}

pub(super) fn execute_envelopes<S: AcpStore>(
    queue: &Arc<Queue>,
    store: &mut S,
    envelopes: Vec<Envelope>,
    prepare: &Arc<workspace_capture::Prepare>,
) {
    let dequeued_at = Instant::now();
    let ready: Vec<Envelope> = envelopes
        .into_iter()
        .filter_map(|envelope| {
            let wait_us = dequeued_at
                .saturating_duration_since(envelope.enqueued_at)
                .as_micros()
                .min(u64::MAX as u128) as u64;
            queue.metrics.record_queue_wait_us(wait_us);
            begin(queue, envelope, prepare)
        })
        .collect();
    if ready.is_empty() {
        return;
    }
    let group: Vec<&[StoreMutation]> = ready
        .iter()
        .map(|envelope| envelope.mutations.as_slice())
        .collect();
    let commit_started = Instant::now();
    let results = store.commit_group(&group);
    let commit_us = commit_started.elapsed().as_micros().min(u64::MAX as u128) as u64;
    queue.metrics.record_group_commit(group.len(), commit_us);
    for (envelope, result) in ready.into_iter().zip(results) {
        queue.metrics.record_outcome(result.is_ok());
        finish(queue, envelope, result);
    }
}

fn begin(
    queue: &Arc<Queue>,
    envelope: Envelope,
    prepare: &Arc<workspace_capture::Prepare>,
) -> Option<Envelope> {
    if now_millis() >= envelope.deadline_millis {
        queue.metrics.record_outcome(false);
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

pub(super) fn next_envelopes(queue: &Queue) -> Vec<Envelope> {
    let mut state = lock(&queue.state);
    loop {
        if let Some(index) = state
            .control
            .iter()
            .enumerate()
            .filter(|(_, envelope)| !workspace_capture::blocked(&state, envelope))
            .min_by_key(|(_, envelope)| (envelope.priority_deadline_millis, envelope.sequence))
            .map(|(index, _)| index)
        {
            if !state.data.is_empty() {
                queue.metrics.record_control_preemption();
            }
            let envelope = state.control.swap_remove(index);
            workspace_capture::resume(&mut state, &envelope);
            return vec![envelope];
        }
        if let Some(index) = state
            .data
            .iter()
            .position(|envelope| !workspace_capture::blocked(&state, envelope))
        {
            let first = state.data.remove(index).expect("selected data envelope");
            workspace_capture::resume(&mut state, &first);
            let mut batch = vec![first];
            if can_group_commit(&batch[0]) {
                let max_bytes = LIMITS.queues.journal_bytes_per_transaction as usize;
                let mut group_bytes = batch[0].retained_bytes();
                let mut skipped_owners: std::collections::HashSet<Option<(String, String)>> =
                    std::collections::HashSet::new();
                let mut cursor = 0_usize;
                while batch.len() < MAX_GROUP_COMMIT_ENVELOPES && cursor < state.data.len() {
                    let candidate = &state.data[cursor];
                    let owner = envelope_owner(candidate);
                    let next_bytes = candidate.retained_bytes();
                    let can_take = !skipped_owners.contains(&owner)
                        && !workspace_capture::blocked(&state, candidate)
                        && can_group_commit(candidate)
                        && group_bytes.saturating_add(next_bytes) <= max_bytes;
                    if can_take {
                        let taken = state.data.remove(cursor).expect("selected data envelope");
                        group_bytes = group_bytes.saturating_add(next_bytes);
                        batch.push(taken);
                    } else {
                        skipped_owners.insert(owner);
                        cursor += 1;
                    }
                }
            }
            return batch;
        }
        if state.aborted || (state.closed && state.workspace_inflight.is_empty()) {
            return Vec::new();
        }
        state = queue
            .ready
            .wait(state)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

fn envelope_owner(envelope: &Envelope) -> Option<(String, String)> {
    envelope
        .mutations
        .first()
        .and_then(workspace_capture::owner)
        .map(|(project, chat)| (project.as_str().to_owned(), chat.as_str().to_owned()))
}

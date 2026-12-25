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
    mut envelopes: Vec<Envelope>,
    prepare: &Arc<workspace_capture::Prepare>,
) {
    if envelopes.len() == 1 {
        execute_envelope(
            queue,
            store,
            envelopes.pop().expect("single envelope"),
            prepare,
        );
        return;
    }
    let now = now_millis();
    let mut ready = Vec::with_capacity(envelopes.len());
    for envelope in envelopes {
        if now >= envelope.deadline_millis {
            workspace_capture::discard(&envelope);
            envelope
                .acknowledgement
                .complete(Err(JournalError::Deadline));
            continue;
        }
        let execute = {
            let state = lock(&queue.state);
            !state.aborted && envelope.acknowledgement.begin_execution()
        };
        if !execute {
            envelope.acknowledgement.close();
            workspace_capture::discard(&envelope);
            continue;
        }
        ready.push(envelope);
    }
    if ready.is_empty() {
        return;
    }
    let slices: Vec<&[StoreMutation]> = ready
        .iter()
        .map(|envelope| envelope.mutations.as_slice())
        .collect();
    let results = store.commit_group(&slices);
    for (mut envelope, result) in ready.into_iter().zip(results) {
        let store_commit_unknown = matches!(&result, Err(StoreError::CommitUnknown));
        crate::turn_workspace::discard_rejected_staging(
            envelope.workspace_database.as_ref(),
            &envelope.mutations,
            &result,
        );
        let caller_commit_unknown = envelope
            .acknowledgement
            .complete(result.map_err(JournalError::Store));
        if (store_commit_unknown || caller_commit_unknown)
            && let Some(reservation) = envelope.reservation.take()
        {
            lock(&queue.state).unknown_reservations.push(reservation);
        }
    }
}

fn execute_envelope<S: AcpStore>(
    queue: &Arc<Queue>,
    store: &mut S,
    envelope: Envelope,
    prepare: &Arc<workspace_capture::Prepare>,
) {
    if now_millis() >= envelope.deadline_millis {
        workspace_capture::discard(&envelope);
        envelope
            .acknowledgement
            .complete(Err(JournalError::Deadline));
        return;
    }
    let mut envelope = match workspace_capture::defer(queue, envelope, prepare) {
        Some(envelope) => envelope,
        None => return,
    };
    let execute = {
        let state = lock(&queue.state);
        !state.aborted && envelope.acknowledgement.begin_execution()
    };
    if !execute {
        envelope.acknowledgement.close();
        workspace_capture::discard(&envelope);
        return;
    }
    if let Some(Err(error)) = envelope.workspace_result.take() {
        tracing::warn!(
            ?error,
            "Workspace capture failed; committing terminal turn without evidence"
        );
        crate::turn_workspace::discard_rejected_staging(
            envelope.workspace_database.as_ref(),
            &envelope.mutations,
            &Err(error),
        );
    }
    let result = store.commit(&envelope.mutations);
    let store_commit_unknown = matches!(&result, Err(StoreError::CommitUnknown));
    crate::turn_workspace::discard_rejected_staging(
        envelope.workspace_database.as_ref(),
        &envelope.mutations,
        &result,
    );
    let caller_commit_unknown = envelope
        .acknowledgement
        .complete(result.map_err(JournalError::Store));
    if (store_commit_unknown || caller_commit_unknown)
        && let Some(reservation) = envelope.reservation.take()
    {
        lock(&queue.state).unknown_reservations.push(reservation);
    }
}

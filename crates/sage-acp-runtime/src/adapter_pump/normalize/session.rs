use super::super::{
    coalescer::NormalizedFact,
    error::AdapterPumpError,
    events::{DurableAdapterEvent, SessionScope},
};

pub(crate) fn session_fact(
    scope: SessionScope,
    event: sage_acp_protocol::intent::session_event::SessionScopedEvent,
    now_millis: i64,
) -> Result<NormalizedFact, AdapterPumpError> {
    let bytes = serde_json::to_vec(&event)
        .map_err(|_| AdapterPumpError::BatchCapacity)?
        .len();
    Ok(NormalizedFact::new(
        DurableAdapterEvent::Session {
            scope,
            event,
            now_millis,
        },
        bytes,
    ))
}

impl<A, J, R> super::AdapterPump<A, J, R>
where
    A: super::HarnessAdapter,
    J: super::AdapterBatchJournal,
    R: super::ResourceMapper,
{
    pub(crate) fn seed_session_events(
        &mut self,
        mut events: sage_acp_protocol::intent::session_event::PendingSessionEvents,
        now_millis: i64,
    ) {
        let facts = events
            .take()
            .into_iter()
            .filter_map(|event| session_fact(self.session_scope(), event, now_millis).ok())
            .collect::<Vec<_>>();
        let bytes = facts.iter().map(|fact| fact.payload_bytes).sum::<usize>();
        let count = facts.len();
        if count > 0 && self.pending.push(facts, bytes, now_millis).is_err() {
            tracing::warn!(
                count,
                "dropped session events buffered before the first turn"
            );
        }
    }
}

use sage_core::sync::lock;
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

const MAX_PENDING_TUPLES: usize = 32;

use tokio::{sync::Notify, task::JoinHandle};

use super::TurnNotice;
use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::contract::{
    EntityRevision, ProjectionRevision, SageChatId, SageItemId, SageProjectId, SageTurnId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamTextDeltaKind {
    AssistantText,
    ThoughtSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamTextDelta {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub turn_id: SageTurnId,
    pub item_id: SageItemId,
    pub kind: StreamTextDeltaKind,
    pub base_revision: EntityRevision,
    pub item_revision: EntityRevision,
    pub projection_revision: ProjectionRevision,
    pub base_byte_len: Option<u32>,
    pub delta_text: String,
}

pub type NotificationSinkFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), NotificationError>> + Send + 'a>>;

pub trait NotificationSink: Send + Sync + 'static {
    fn observe_committed_projection(&self, _event: &ProjectionChangedV1) {}
    fn observe_turn_notice(&self, _event: &ProjectionChangedV1) {}
    fn observe_stream_delta(&self, _delta: StreamTextDelta) {}
    fn observe_recovery_required(&self, _reason: NotificationRecovery) {}
    fn publish<'a>(&'a self, event: ProjectionChangedV1) -> NotificationSinkFuture<'a>;
    fn publish_with_delta_hint<'a>(
        &'a self,
        event: ProjectionChangedV1,
        _text_delta_only: bool,
    ) -> NotificationSinkFuture<'a> {
        self.publish(event)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotificationError {
    #[error("the projection notification sink is unavailable")]
    SinkUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationRecovery {
    TupleContention,
    SinkFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishOutcome {
    Scheduled,
    Coalesced,
    SuppressedInactive,
    BootstrapRequired,
    RecoveryRequired(NotificationRecovery),
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PublishError {
    #[error("projection notification revision must be positive")]
    InvalidRevision,
}

type TupleKey = (String, String);

fn tuple_key(event: &ProjectionChangedV1) -> TupleKey {
    (
        event.chat_id.as_str().to_owned(),
        event.session_id.as_str().to_owned(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Running,
    RecoveryRequired(NotificationRecovery),
    Shutdown,
}

#[derive(Debug)]
struct State {
    lifecycle: Lifecycle,
    active_project: Option<SageProjectId>,
    active_stream_project: Option<SageProjectId>,
    greatest_revisions: BTreeMap<TupleKey, (ProjectionRevision, u64)>,
    pending: BTreeMap<TupleKey, (ProjectionChangedV1, bool)>,
    in_flight: bool,
    bootstrap_ack_pending: bool,
    wake_scheduled: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            lifecycle: Lifecycle::Running,
            active_project: None,
            active_stream_project: None,
            greatest_revisions: BTreeMap::new(),
            pending: BTreeMap::new(),
            in_flight: false,
            bootstrap_ack_pending: false,
            wake_scheduled: false,
        }
    }
}

struct Inner {
    state: Mutex<State>,
    wake: Notify,
    recovery_wake: Notify,
    sink: Arc<dyn NotificationSink>,
}

pub struct ProjectionNotifier {
    inner: Arc<Inner>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ProjectionNotifier {
    #[cfg(any(test, feature = "test-support"))]
    pub fn start(sink: Arc<dyn NotificationSink>) -> Self {
        Self::start_with(sink, tokio::spawn)
    }

    pub fn start_with(
        sink: Arc<dyn NotificationSink>,
        spawn: impl FnOnce(Pin<Box<dyn Future<Output = ()> + Send + 'static>>) -> JoinHandle<()>,
    ) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(State::default()),
            wake: Notify::new(),
            recovery_wake: Notify::new(),
            sink,
        });
        let worker_inner = Arc::clone(&inner);
        let worker = spawn(Box::pin(async move { run(worker_inner).await }));
        Self {
            inner,
            worker: Mutex::new(Some(worker)),
        }
    }

    pub fn publish_stream_delta(&self, delta: StreamTextDelta) {
        let running = lock(&self.inner.state).lifecycle == Lifecycle::Running;
        if running {
            self.inner.sink.observe_stream_delta(delta);
        }
    }

    pub fn publish_committed(
        &self,
        event: ProjectionChangedV1,
    ) -> Result<PublishOutcome, PublishError> {
        self.publish_committed_with(event, TurnNotice::None)
    }

    pub(crate) fn publish_committed_with(
        &self,
        event: ProjectionChangedV1,
        turn_notice: TurnNotice,
    ) -> Result<PublishOutcome, PublishError> {
        self.publish_committed_with_delta_hint(event, turn_notice, false)
    }

    pub fn publish_committed_with_delta_hint(
        &self,
        event: ProjectionChangedV1,
        turn_notice: TurnNotice,
        text_delta_only: bool,
    ) -> Result<PublishOutcome, PublishError> {
        if event.projection_revision == ProjectionRevision::ZERO {
            return Err(PublishError::InvalidRevision);
        }
        self.inner.sink.observe_committed_projection(&event);
        if turn_notice == TurnNotice::Possible {
            self.inner.sink.observe_turn_notice(&event);
        }
        let key = tuple_key(&event);
        let mut notify = false;
        let outcome = {
            let mut state = lock(&self.inner.state);
            match state.lifecycle {
                Lifecycle::Shutdown => PublishOutcome::Shutdown,
                Lifecycle::RecoveryRequired(reason) => PublishOutcome::RecoveryRequired(reason),
                Lifecycle::Running
                    if state
                        .active_project
                        .as_ref()
                        .is_some_and(|project| project != &event.project_id) =>
                {
                    PublishOutcome::SuppressedInactive
                }
                Lifecycle::Running
                    if state
                        .active_stream_project
                        .as_ref()
                        .is_some_and(|project| project != &event.project_id)
                        || (!state.pending.contains_key(&key)
                            && state.pending.len() >= MAX_PENDING_TUPLES) =>
                {
                    state.lifecycle =
                        Lifecycle::RecoveryRequired(NotificationRecovery::TupleContention);
                    state.pending.clear();
                    state.greatest_revisions.clear();
                    state.bootstrap_ack_pending = false;
                    PublishOutcome::BootstrapRequired
                }
                Lifecycle::Running => {
                    state
                        .active_stream_project
                        .get_or_insert_with(|| event.project_id.clone());
                    let incoming = (event.projection_revision, event.child_projection_epoch);
                    let outcome = match state.greatest_revisions.get(&key) {
                        Some(&revision) if incoming <= revision => PublishOutcome::Coalesced,
                        _ => {
                            if state.greatest_revisions.len() >= 256
                                && !state.greatest_revisions.contains_key(&key)
                            {
                                let state = &mut *state;
                                let pending = &state.pending;
                                state
                                    .greatest_revisions
                                    .retain(|k, _| pending.contains_key(k));
                            }
                            state.greatest_revisions.insert(key.clone(), incoming);
                            match state.pending.get_mut(&key) {
                                Some((prev_event, prev_delta_only)) => {
                                    *prev_event = event;
                                    *prev_delta_only = *prev_delta_only && text_delta_only;
                                    PublishOutcome::Coalesced
                                }
                                None => {
                                    state.pending.insert(key, (event, text_delta_only));
                                    PublishOutcome::Scheduled
                                }
                            }
                        }
                    };
                    if !state.pending.is_empty() && !state.wake_scheduled {
                        state.wake_scheduled = true;
                        notify = true;
                    }
                    outcome
                }
            }
        };
        if notify {
            self.inner.wake.notify_one();
        }
        if outcome == PublishOutcome::BootstrapRequired {
            self.inner
                .sink
                .observe_recovery_required(NotificationRecovery::TupleContention);
            self.inner.recovery_wake.notify_one();
        }
        Ok(outcome)
    }

    pub fn set_active_project(&self, project_id: SageProjectId) {
        let mut state = lock(&self.inner.state);
        state.active_project = Some(project_id.clone());
        if state
            .active_stream_project
            .as_ref()
            .is_some_and(|project| project != &project_id)
        {
            state.pending.clear();
            state.active_stream_project = None;
            state.greatest_revisions.clear();
            if !state.in_flight {
                state.wake_scheduled = false;
            }
        }
    }

    pub fn acknowledge_authoritative_bootstrap(&self) -> bool {
        let mut state = lock(&self.inner.state);
        if !matches!(state.lifecycle, Lifecycle::RecoveryRequired(_)) {
            return false;
        }
        if state.in_flight {
            state.bootstrap_ack_pending = true;
            return true;
        }
        finish_authoritative_bootstrap(&mut state);
        drop(state);
        self.inner.recovery_wake.notify_waiters();
        true
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn shutdown(&self) -> bool {
        self.shutdown_with_timeout(Duration::from_millis(
            sage_core::limits::LIMITS.deadlines_ms.explicit_close,
        ))
        .await
    }

    pub async fn shutdown_with_timeout(&self, timeout: Duration) -> bool {
        match self.stop() {
            Some(worker) => tokio::time::timeout(timeout, worker).await.is_ok(),
            None => true,
        }
    }

    fn stop(&self) -> Option<JoinHandle<()>> {
        {
            let mut state = lock(&self.inner.state);
            *state = State {
                lifecycle: Lifecycle::Shutdown,
                in_flight: state.in_flight,
                ..State::default()
            };
        }
        self.inner.recovery_wake.notify_one();
        lock(&self.worker).take().inspect(|worker| worker.abort())
    }
}

impl Drop for ProjectionNotifier {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run(inner: Arc<Inner>) {
    loop {
        inner.wake.notified().await;
        loop {
            let next = {
                let mut state = lock(&inner.state);
                if state.lifecycle == Lifecycle::Shutdown {
                    return;
                }
                if state.lifecycle == Lifecycle::Running {
                    match state.pending.pop_first() {
                        Some((_, entry)) => {
                            state.in_flight = true;
                            Some(entry)
                        }
                        None => {
                            state.in_flight = false;
                            state.wake_scheduled = false;
                            None
                        }
                    }
                } else {
                    state.in_flight = false;
                    state.wake_scheduled = false;
                    None
                }
            };
            let Some((event, text_delta_only)) = next else {
                break;
            };
            let result = inner
                .sink
                .publish_with_delta_hint(event, text_delta_only)
                .await;
            let mut state = lock(&inner.state);
            state.in_flight = false;
            if result.is_err() {
                state.lifecycle = Lifecycle::RecoveryRequired(NotificationRecovery::SinkFailure);
                state.pending.clear();
                state.active_stream_project = None;
                state.greatest_revisions.clear();
                state.bootstrap_ack_pending = false;
                state.wake_scheduled = false;
                drop(state);
                inner
                    .sink
                    .observe_recovery_required(NotificationRecovery::SinkFailure);
                inner.recovery_wake.notify_one();
                break;
            }
            let recovery_settled = if state.bootstrap_ack_pending
                && matches!(state.lifecycle, Lifecycle::RecoveryRequired(_))
            {
                finish_authoritative_bootstrap(&mut state);
                true
            } else {
                false
            };
            if state.lifecycle != Lifecycle::Running || state.pending.is_empty() {
                let recovery_ready = matches!(state.lifecycle, Lifecycle::RecoveryRequired(_));
                state.active_stream_project = None;
                state.greatest_revisions.clear();
                state.wake_scheduled = false;
                drop(state);
                if recovery_settled {
                    inner.recovery_wake.notify_waiters();
                } else if recovery_ready {
                    inner.recovery_wake.notify_one();
                }
                break;
            }
        }
    }
}

fn finish_authoritative_bootstrap(state: &mut State) {
    state.lifecycle = Lifecycle::Running;
    state.active_stream_project = None;
    state.greatest_revisions.clear();
    state.bootstrap_ack_pending = false;
}

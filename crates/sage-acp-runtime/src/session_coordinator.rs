use std::sync::Arc;

use sage_acp_core::ProjectionChangedV1;
use sage_acp_core::ZeroProcessToken;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    lifecycle::TurnTerminalOutcome,
    scheduler::{RuntimeOwner, Scheduler, SchedulerError, TreeLease},
};
use sage_acp_store::{
    ActivateSessionCommand, CloseSessionCommand, CompleteActivationCommand, FinalizeCloseCommand,
    ParkSessionCommand, RecoverRuntimeCommand, SessionMutation, StartSessionCommand, StoreCommit,
    StoreError, StoreMutation, StoreMutationResult,
};

use super::{
    coordinator::{PrepareDispatch, ProjectIntentAuthority, SendCoordinator},
    journal::{JournalError, JournalHandle, JournalLane, now_millis},
    projection_publisher::{
        ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher, TurnNotice,
    },
};

mod lease;
mod operations;

#[derive(Debug, thiserror::Error)]
pub enum SessionCoordinatorError {
    #[error("the session/runtime owner is stale or foreign")]
    Intent,
    #[error("the session tree has already converged to zero processes")]
    Converged,
    #[error(transparent)]
    Scheduler(#[from] SchedulerError),
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error(transparent)]
    Projection(#[from] ProjectionPublishError),
    #[error("journal returned an unexpected session mutation result")]
    JournalProtocol,
    #[error("projection mailbox changed owner; authoritative bootstrap is required")]
    BootstrapRequired,
}

#[derive(Clone)]
pub struct SessionCoordinator {
    journal: JournalHandle,
    scheduler: Scheduler,
    publisher: Arc<dyn ProjectionPublisher>,
}

impl std::fmt::Debug for SessionCoordinator {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionCoordinator")
            .field("journal", &self.journal)
            .field("scheduler", &self.scheduler)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct ZeroProcessProof {
    owner: RuntimeOwner,
}

#[derive(Debug)]
pub struct SessionTreeLease {
    coordinator: SessionCoordinator,
    owner: RuntimeOwner,
    tree: Option<TreeLease>,
}

pub struct ActivationFailure {
    pub error: SessionCoordinatorError,
    pub recovery: Option<ActivationRecovery>,
}

#[derive(Debug)]
pub struct ActivationRecovery {
    coordinator: SessionCoordinator,
    owner: RuntimeOwner,
    command: ActivateSessionCommand,
    tree: TreeLease,
    committed: Option<SessionMutation>,
}

impl std::fmt::Debug for ActivationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ActivationFailure")
            .field("error", &self.error)
            .field("recovery_retained", &self.recovery.is_some())
            .finish()
    }
}

impl ActivationRecovery {
    pub fn owner(&self) -> &RuntimeOwner {
        &self.owner
    }

    pub async fn retry(self) -> Result<SessionTreeLease, Box<ActivationFailure>> {
        let Self {
            coordinator,
            owner,
            command,
            tree,
            mut committed,
        } = self;
        if committed.is_none() {
            let commit = match coordinator.journal.enqueue_one(
                JournalLane::Data,
                StoreMutation::ActivateSession(command.clone()),
                deadline(JournalLane::Data),
            ) {
                Ok(ticket) => match ticket.committed().await {
                    Ok(commit) => commit,
                    Err(error) => {
                        return Err(Box::new(ActivationFailure {
                            error: error.into(),
                            recovery: Some(Self {
                                coordinator,
                                owner,
                                command,
                                tree,
                                committed: None,
                            }),
                        }));
                    }
                },
                Err(error) => {
                    return Err(Box::new(ActivationFailure {
                        error: error.into(),
                        recovery: Some(Self {
                            coordinator,
                            owner,
                            command,
                            tree,
                            committed: None,
                        }),
                    }));
                }
            };
            committed = match one_session(commit) {
                Ok(mutation) => Some(mutation),
                Err(error) => {
                    return Err(Box::new(ActivationFailure {
                        error,
                        recovery: Some(Self {
                            coordinator,
                            owner,
                            command,
                            tree,
                            committed: None,
                        }),
                    }));
                }
            };
        }
        let mutation = committed.as_ref().expect("activation commit retained");
        if let Err(error) = validate_mutation(&owner, mutation)
            .and_then(|()| coordinator.publish(&owner.project_id, &owner.chat_id, mutation))
        {
            return Err(Box::new(ActivationFailure {
                error,
                recovery: Some(Self {
                    coordinator,
                    owner,
                    command,
                    tree,
                    committed,
                }),
            }));
        }
        Ok(SessionTreeLease {
            coordinator,
            owner,
            tree: Some(tree),
        })
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    pub fn shutdown_before_process_launch(self) -> Result<(), Self> {
        let Self {
            coordinator,
            owner,
            command,
            tree,
            committed,
        } = self;
        match tree.zero_process_converged_retained() {
            Ok(()) => Ok(()),
            Err((tree, _)) => Err(Self {
                coordinator,
                owner,
                command,
                tree,
                committed,
            }),
        }
    }
}

fn one_session(commit: StoreCommit) -> Result<SessionMutation, SessionCoordinatorError> {
    match commit.results.as_slice() {
        [StoreMutationResult::Session(mutation)]
            if mutation.projection_revision == commit.projection_revision =>
        {
            Ok(mutation.clone())
        }
        _ => Err(SessionCoordinatorError::JournalProtocol),
    }
}

fn validate_mutation(
    owner: &RuntimeOwner,
    mutation: &SessionMutation,
) -> Result<(), SessionCoordinatorError> {
    if mutation.session_id != owner.session_id
        || mutation.runtime_epoch != Some(owner.runtime_epoch)
    {
        return Err(SessionCoordinatorError::JournalProtocol);
    }
    Ok(())
}

fn release_known_prelaunch(
    tree: TreeLease,
    error: JournalError,
) -> Result<SessionTreeLease, Box<ActivationFailure>> {
    match tree.zero_process_converged() {
        Ok(()) => Err(Box::new(ActivationFailure {
            error: error.into(),
            recovery: None,
        })),
        Err(scheduler) => Err(Box::new(ActivationFailure {
            error: scheduler.into(),
            recovery: None,
        })),
    }
}

fn commit_unknown(error: &JournalError) -> bool {
    matches!(error, JournalError::Store(StoreError::CommitUnknown))
}

fn deadline(lane: JournalLane) -> u64 {
    now_millis().saturating_add(match lane {
        JournalLane::Data => 30_000,
        JournalLane::Control => 5_000,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use crate::ProjectionMailbox;
    use sage_acp_protocol::{
        contract::{ClientIntentId, EntityRevision, ProjectionRevision, RequiredText, SageTurnId},
        intent::ExternalId,
        lifecycle::{SessionState, TurnTerminalReason},
    };
    use sage_acp_store::{
        AbortActivationCommand, AcpStore, ActivationAbortCategory, MutationDisposition,
        RecoveryReport,
    };

    use super::*;

    type Step = (&'static str, Result<StoreCommit, StoreError>);

    struct FakeStore {
        steps: VecDeque<Step>,
        scheduler: Scheduler,
    }

    impl AcpStore for FakeStore {
        fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
            let [mutation] = batch else {
                return Err(StoreError::BatchShape);
            };
            let (expected, result) = self.steps.pop_front().expect("an expected commit");
            assert_eq!(kind(mutation), expected);
            assert!(
                expected != "activate" || self.scheduler.active().is_some(),
                "the tree is reserved before the commit"
            );
            result
        }
    }

    struct Harness {
        coordinator: SessionCoordinator,
        scheduler: Scheduler,
        journal: JournalHandle,
        runner: tokio::task::JoinHandle<()>,
        mailbox: Arc<ProjectionMailbox>,
    }

    impl Harness {
        fn new(steps: impl Into<VecDeque<Step>>) -> Self {
            let scheduler = Scheduler::new();
            let mailbox = Arc::new(ProjectionMailbox::default());
            let (journal, runner) = JournalHandle::new(FakeStore {
                steps: steps.into(),
                scheduler: scheduler.clone(),
            });
            Self {
                coordinator: SessionCoordinator::new(
                    journal.clone(),
                    scheduler.clone(),
                    mailbox.clone(),
                ),
                scheduler,
                journal,
                runner: runner.spawn(),
                mailbox,
            }
        }

        async fn activated(steps: impl IntoIterator<Item = Step>) -> (Self, SessionTreeLease) {
            let activated = ok("activate", 2, SessionState::Starting);
            let h = Self::new(
                std::iter::once(activated)
                    .chain(steps)
                    .collect::<VecDeque<_>>(),
            );
            let lease = h
                .coordinator
                .activate_session(activate("one"))
                .await
                .unwrap();
            h.published(2);
            (h, lease)
        }

        fn published(&self, value: u64) {
            let event = self.mailbox.take().expect("a published change");
            assert_eq!(event.projection_revision, revision(value));
        }

        fn hold_mailbox_for_another_chat(&self) {
            self.mailbox
                .publish_committed(ProjectionChangedV1 {
                    project_id: project("foreign"),
                    chat_id: chat("foreign"),
                    session_id: session_id("foreign"),
                    projection_revision: revision(1),
                    child_projection_epoch: 0,
                })
                .unwrap();
        }

        async fn finish(self) {
            self.journal.close_when_drained();
            self.runner.await.unwrap();
        }
    }

    #[test]
    fn an_activation_the_store_refused_gives_the_tree_back() {
        runtime().block_on(async {
            let refused = StoreError::Conflict {
                resource: "fixture",
            };
            let h = Harness::new([("activate", Err(refused))]);
            assert!(
                h.coordinator
                    .activate_session(activate("one"))
                    .await
                    .is_err()
            );
            assert!(h.scheduler.active().is_none());
            h.finish().await;
        });
    }

    #[test]
    fn an_activation_that_may_be_saved_keeps_the_only_tree_and_can_be_retried() {
        runtime().block_on(async {
            for store_answers in [true, false] {
                let saved = ok("activate", 2, SessionState::Starting);
                let h = if store_answers {
                    let h = Harness::new([saved]);
                    h.hold_mailbox_for_another_chat();
                    h
                } else {
                    Harness::new([("activate", Err(StoreError::CommitUnknown)), saved])
                };
                let failed = h.coordinator.activate_session(activate("one")).await;
                let failure = failed.unwrap_err();
                assert!(match failure.error {
                    SessionCoordinatorError::BootstrapRequired => store_answers,
                    SessionCoordinatorError::Journal(error) =>
                        !store_answers && commit_unknown(&error),
                    _ => false,
                });
                assert!(matches!(
                    h.coordinator.activate_session(activate("two")).await,
                    Err(failure) if matches!(
                        failure.error,
                        SessionCoordinatorError::Scheduler(SchedulerError::TreeCapacity)
                    )
                ));
                h.mailbox.take();

                let recovery = failure.recovery.expect("the tree is kept");
                let mut lease = recovery.retry().await.expect("the saved activation");
                assert_eq!(lease.owner(), &owner("one"));
                h.published(2);
                let mut foreign = complete();
                foreign.session_id = session_id("foreign");
                assert!(matches!(
                    lease.complete_activation(foreign).await,
                    Err(SessionCoordinatorError::Intent)
                ));
                drop(lease);
                assert!(h.scheduler.active().is_some(), "Drop must fail closed");
                h.finish().await;
            }
        });
    }

    #[test]
    fn close_and_park_converge_only_with_exact_zero_process_proof() {
        runtime().block_on(async {
            for closes in [true, false] {
                let ready = ok("complete", 3, SessionState::Ready);
                let steps = if closes {
                    vec![
                        ready,
                        ok("close", 4, SessionState::Closing),
                        ok("finalize", 5, SessionState::Closed),
                    ]
                } else {
                    vec![ready, ok("park", 4, SessionState::Ready)]
                };
                let (h, mut lease) = Harness::activated(steps).await;
                lease.complete_activation(complete()).await.unwrap();
                h.published(3);
                if closes {
                    lease.close_session(close()).await.unwrap();
                    h.published(4);
                }
                for (proven, converges) in [("foreign", false), ("one", true)] {
                    let proof = ZeroProcessProof::confirmed(owner(proven));
                    let result = if closes {
                        let finalize = FinalizeCloseCommand { request: close() };
                        lease
                            .finalize_close_after_zero_process_retained(finalize, proof)
                            .await
                            .map_err(|(error, _)| error)
                    } else {
                        lease.park_after_zero_process(park(), proof).await
                    };
                    match result {
                        Ok(_) => assert!(converges),
                        Err(SessionCoordinatorError::Intent) => assert!(!converges),
                        Err(error) => panic!("{error}"),
                    }
                    assert_eq!(h.scheduler.active().is_none(), converges);
                }
                h.finish().await;
            }
        });
    }

    #[test]
    fn activation_abort_retains_proof_across_commit_unknown_then_converges() {
        runtime().block_on(async {
            let (h, mut lease) = Harness::activated([
                ("abort", Err(StoreError::CommitUnknown)),
                ok("abort", 3, SessionState::Created),
            ])
            .await;
            let proof = ZeroProcessProof::confirmed(owner("one"));
            let (error, proof) = lease
                .abort_activation_after_zero_process_retained(abort(), proof)
                .await
                .unwrap_err();
            assert!(
                matches!(error, SessionCoordinatorError::Journal(error) if commit_unknown(&error))
            );
            assert!(h.scheduler.active().is_some());
            assert!(h.mailbox.take().is_none(), "published before the commit");

            lease
                .abort_activation_after_zero_process_retained(abort(), proof)
                .await
                .unwrap();
            assert!(h.scheduler.active().is_none());
            h.finish().await;
        });
    }

    #[test]
    fn a_lost_runtime_is_released_once_its_recovery_is_saved_and_published() {
        runtime().block_on(async {
            let (h, lease) = Harness::activated([
                ("recoverRuntime", Err(StoreError::CommitUnknown)),
                recovered(1),
                recovered(0),
                recovered(0),
            ])
            .await;
            let tree = lease.tree.as_ref().unwrap();
            let turn_id = SageTurnId::parse("turn-live").unwrap();
            drop(tree.reserve_turn().unwrap().bind(turn_id).unwrap());
            drop(lease);
            #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
            let recover = |proof| {
                let lost = TurnTerminalReason::HarnessExited.into();
                h.coordinator
                    .recover_runtime_after_zero_process_retained(owner("one"), proof, lost)
            };

            let proof = ZeroProcessProof::confirmed(owner("one"));
            let (error, proof) = recover(proof).unwrap_err();
            assert!(
                matches!(error, SessionCoordinatorError::Journal(error) if commit_unknown(&error))
            );
            assert!(h.scheduler.active().unwrap().turn_reserved);

            h.hold_mailbox_for_another_chat();
            let (error, proof) = recover(proof).unwrap_err();
            assert!(matches!(error, SessionCoordinatorError::BootstrapRequired));
            assert!(h.scheduler.active().is_some());
            h.mailbox.take();

            for proof in [proof, ZeroProcessProof::confirmed(owner("one"))] {
                recover(proof).unwrap();
                assert!(h.scheduler.active().is_none());
                h.published(4);
            }
            h.finish().await;
        });
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap()
    }

    fn ok(kind: &'static str, value: u64, state: SessionState) -> Step {
        let commit = StoreCommit {
            projection_revision: revision(value),
            results: vec![StoreMutationResult::Session(SessionMutation {
                session_id: session_id("one"),
                runtime_epoch: Some(RuntimeEpoch::new(1).unwrap()),
                state,
                revision: EntityRevision::new(value).unwrap(),
                projection_revision: revision(value),
                disposition: MutationDisposition::Applied,
            })],
        };
        (kind, Ok(commit))
    }

    fn recovered(recovered_sessions: usize) -> Step {
        let commit = StoreCommit {
            projection_revision: revision(4),
            results: vec![StoreMutationResult::Recovery(RecoveryReport {
                recovered_sessions,
                terminal_turn: None,
                projection_revision: Some(revision(4)),
            })],
        };
        ("recoverRuntime", Ok(commit))
    }

    fn activate(value: &str) -> ActivateSessionCommand {
        ActivateSessionCommand {
            project_id: project(value),
            chat_id: chat(value),
            expected_projection_revision: revision(1),
            client_intent_id: ClientIntentId::parse(format!("activate-{value}")).unwrap(),
            session_id: session_id(value),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            artifact_digest: "b".repeat(64),
            now_millis: 2,
        }
    }

    fn complete() -> CompleteActivationCommand {
        CompleteActivationCommand {
            project_id: project("one"),
            chat_id: chat("one"),
            session_id: session_id("one"),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            binding_digest: "a".repeat(64),
            artifact_digest: "b".repeat(64),
            external_session_id: ExternalId::new("session", "external").unwrap(),
            capabilities_json: "{}".into(),
            now_millis: 3,
        }
    }

    fn close() -> CloseSessionCommand {
        CloseSessionCommand {
            project_id: project("one"),
            chat_id: chat("one"),
            expected_projection_revision: revision(3),
            client_intent_id: ClientIntentId::parse("close-one").unwrap(),
            session_id: session_id("one"),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            now_millis: 4,
        }
    }

    fn abort() -> AbortActivationCommand {
        AbortActivationCommand {
            project_id: project("one"),
            chat_id: chat("one"),
            session_id: session_id("one"),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            binding_digest: "a".repeat(64),
            artifact_digest: "b".repeat(64),
            category: ActivationAbortCategory::AssemblyFailure,
            now_millis: 4,
        }
    }

    fn park() -> ParkSessionCommand {
        ParkSessionCommand {
            project_id: project("one"),
            chat_id: chat("one"),
            session_id: session_id("one"),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            exit_kind: RequiredText::new("exit", "idle").unwrap(),
            now_millis: 4,
        }
    }

    fn owner(value: &str) -> RuntimeOwner {
        RuntimeOwner {
            project_id: project(value),
            chat_id: chat(value),
            session_id: session_id(value),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        }
    }

    fn project(value: &str) -> SageProjectId {
        SageProjectId::parse(format!("project-{value}")).unwrap()
    }

    fn chat(value: &str) -> SageChatId {
        SageChatId::parse(format!("chat-{value}")).unwrap()
    }

    fn session_id(value: &str) -> SageAgentSessionId {
        SageAgentSessionId::parse(format!("session-{value}")).unwrap()
    }

    fn revision(value: u64) -> ProjectionRevision {
        ProjectionRevision::new(value).unwrap()
    }

    fn kind(mutation: &StoreMutation) -> &'static str {
        match mutation {
            StoreMutation::ActivateSession(_) => "activate",
            StoreMutation::CompleteActivation(_) => "complete",
            StoreMutation::AbortActivation(_) => "abort",
            StoreMutation::CloseSession(_) => "close",
            StoreMutation::FinalizeClose(_) => "finalize",
            StoreMutation::ParkSession(_) => "park",
            StoreMutation::RecoverRuntimeAfterZero(_) => "recoverRuntime",
            _ => "unexpected",
        }
    }
}

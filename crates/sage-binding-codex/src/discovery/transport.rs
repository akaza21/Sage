use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use crate::{AdmittedCodexBinding, CodexRuntime};
use sage_acp_core::{
    AdapterRuntimeError, Frame, FrameWriteOutcome, LaunchFailure, OutboundFrame,
    PlatformSupervisor, StdinEndpoint, TreeCapacityPool, TreeControl, TreeExit, ZeroProcessToken,
    end_tree_before,
};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};
use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;
use sage_project::ProjectRootAuthority;

use super::{
    CodexDiscoveryContent,
    runner::{
        CodexDiscoveryDeadline, CodexDiscoveryRunError, DiscoverySession, DiscoveryTransport,
    },
};

mod reader;
use reader::{ReaderEvent, ReaderThread};

struct Authorities {
    binding: Arc<AdmittedCodexBinding>,
    project_root: sage_project::ProjectRootAuthority,
}

impl Authorities {
    fn revalidate(&self) -> Result<(), CodexDiscoveryRunError> {
        let drifted = self.binding.revalidate().is_err() || self.project_root.revalidate().is_err();
        (!drifted)
            .then_some(())
            .ok_or(CodexDiscoveryRunError::Drift)
    }
}

pub struct AdmittedDiscovery {
    pub content: CodexDiscoveryContent,
    authorities: Authorities,
    runtime_epoch: RuntimeEpoch,
}

impl AdmittedDiscovery {
    pub fn revalidate(&self) -> Result<(), CodexDiscoveryRunError> {
        self.authorities.revalidate()
    }

    pub fn runtime_epoch(&self) -> RuntimeEpoch {
        self.runtime_epoch
    }
}

pub fn discover_admitted(
    binding: Arc<AdmittedCodexBinding>,
    project_root: ProjectRootAuthority,
    runtime_epoch: RuntimeEpoch,
    deadline: CodexDiscoveryDeadline,
    on_launch: impl FnOnce(TreeControl) -> Result<(), CodexDiscoveryRunError>,
) -> Result<AdmittedDiscovery, CodexDiscoveryRunError> {
    let mut transport = ProcessTransport::launch(
        Arc::clone(&binding),
        project_root,
        runtime_epoch,
        deadline,
        on_launch,
    )?;
    let mut session = DiscoverySession::new(&binding, runtime_epoch, &mut transport, deadline);
    let content = session.discover();
    let content = session.finish(content)?;
    deadline.ensure_total()?;
    transport.revalidate()?;
    Ok(AdmittedDiscovery {
        content,
        authorities: transport.authorities,
        runtime_epoch,
    })
}

struct ProcessTransport {
    stdin: StdinEndpoint,
    control: TreeControl,
    authorities: Authorities,
    reader: ReaderThread,
    runtime_epoch: RuntimeEpoch,
}

impl ProcessTransport {
    fn launch(
        binding: Arc<AdmittedCodexBinding>,
        project_root: ProjectRootAuthority,
        runtime_epoch: RuntimeEpoch,
        deadline: CodexDiscoveryDeadline,
        on_launch: impl FnOnce(TreeControl) -> Result<(), CodexDiscoveryRunError>,
    ) -> Result<Self, CodexDiscoveryRunError> {
        let spawn_timeout =
            deadline.operation_remaining(Duration::from_millis(LIMITS.deadlines_ms.spawn))?;
        let session = format!("session-codex-discovery-{}", runtime_epoch.get());
        let session =
            SageAgentSessionId::parse(session).map_err(|_| CodexDiscoveryRunError::Transport)?;
        let mut runtime = CodexRuntime::from_admitted_binding(
            Arc::clone(&binding),
            project_root,
            runtime_epoch,
            session,
        )
        .map_err(map_runtime)?;
        let mut spec = runtime.launch_spec().map_err(map_runtime)?;
        let spawn_ms = u64::try_from(spawn_timeout.as_millis()).unwrap_or(u64::MAX);
        spec.deadlines.spawn_ms = spec.deadlines.spawn_ms.min(spawn_ms);
        spec.absolute_cleanup_deadline = Some(deadline.cleanup_end());
        let lease = TreeCapacityPool::single()
            .try_acquire(spec.limits.descendants)
            .map_err(map_launch)?;
        let tree = PlatformSupervisor::launch(&spec, lease)
            .map_err(|failure| settle_launch_failure(failure, runtime_epoch))?;
        let (mut stdin, stdout, control) = tree.into_parts();
        let started = on_launch(control.clone())
            .map_err(|error| (TreeExit::ParentShutdown, error))
            .and_then(|()| {
                ReaderThread::spawn(stdout, deadline.cleanup_end())
                    .map_err(|error| (TreeExit::ProtocolFailure, error))
            });
        match started {
            Ok(reader) => Ok(Self {
                stdin,
                control,
                authorities: Authorities {
                    binding,
                    project_root: spec.project_root,
                },
                reader,
                runtime_epoch,
            }),
            Err((exit, error)) => {
                stdin.close();
                let ended = control.terminate_zero_before(exit, deadline.cleanup_end());
                ended_epoch(ended, runtime_epoch)?;
                Err(error)
            }
        }
    }
}

fn ended_epoch(
    ended: Result<(TreeExit, ZeroProcessToken), LaunchError>,
    runtime_epoch: RuntimeEpoch,
) -> Result<(), CodexDiscoveryRunError> {
    ended
        .is_ok_and(|(_, zero)| zero.runtime_epoch() == runtime_epoch.get())
        .then_some(())
        .ok_or(CodexDiscoveryRunError::Cleanup)
}

impl DiscoveryTransport for ProcessTransport {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        let outcome = self.stdin.write_frame(frame);
        if !matches!(outcome, FrameWriteOutcome::Complete) {
            tracing::warn!(
                ?outcome,
                "Codex discovery transport classified stdin write failure"
            );
        }
        outcome
    }

    fn read_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, CodexDiscoveryRunError> {
        if self.reader.overflowed() {
            return Err(CodexDiscoveryRunError::Overflow);
        }
        match self.reader.recv_timeout(timeout) {
            Ok(ReaderEvent::Frame(frame)) => Ok(Some(frame)),
            Ok(ReaderEvent::Eof) => {
                tracing::warn!("Codex discovery transport classified stdout EOF");
                Ok(None)
            }
            Ok(ReaderEvent::FramingFailed(error)) => {
                tracing::warn!(
                    ?error,
                    "Codex discovery transport classified stdout framing failure"
                );
                Err(CodexDiscoveryRunError::Framing)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                tracing::warn!("Codex discovery transport classified stdout reader disconnection");
                Err(CodexDiscoveryRunError::ReaderDisconnected)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                tracing::warn!("Codex discovery transport classified read timeout");
                Err(CodexDiscoveryRunError::Timeout)
            }
        }
    }

    fn revalidate(&self) -> Result<(), CodexDiscoveryRunError> {
        if self.reader.overflowed() {
            return Err(CodexDiscoveryRunError::Overflow);
        }
        self.authorities.revalidate()
    }

    fn close_stdin(&mut self) {
        self.stdin.close();
    }

    fn terminate_zero(
        &mut self,
        failed: bool,
        cleanup_end: Instant,
    ) -> Result<(), CodexDiscoveryRunError> {
        let ended = if failed {
            (self.control).terminate_zero_before(TreeExit::ProtocolFailure, cleanup_end)
        } else {
            self.reader.discard_output();
            end_tree_before(&self.control, TreeExit::ParentShutdown, cleanup_end)
        };
        ended_epoch(ended, self.runtime_epoch)?;
        self.reader.finish_before(cleanup_end)
    }
}

fn settle_launch_failure(
    failure: LaunchFailure,
    runtime_epoch: RuntimeEpoch,
) -> CodexDiscoveryRunError {
    let launch_error = failure.error();
    tracing::warn!(
        ?launch_error,
        runtime_epoch = runtime_epoch.get(),
        "Codex discovery process launch failed"
    );
    let token = failure.into_zero_process().or_else(|failure| {
        let (_, recovery) = failure.into_recovery().map_err(drop)?;
        recovery.retry_zero().map_err(drop)
    });
    match token {
        Ok(token) if token.runtime_epoch() == runtime_epoch.get() => map_launch(launch_error),
        _ => CodexDiscoveryRunError::Cleanup,
    }
}

fn map_runtime(_: AdapterRuntimeError) -> CodexDiscoveryRunError {
    CodexDiscoveryRunError::Drift
}

fn map_launch(error: LaunchError) -> CodexDiscoveryRunError {
    if error == LaunchError::PlatformUnavailable {
        CodexDiscoveryRunError::Unavailable
    } else if error == LaunchError::IdentityMismatch {
        tracing::warn!(
            ?error,
            "Codex discovery transport classified launch identity mismatch"
        );
        CodexDiscoveryRunError::LaunchIdentity
    } else {
        tracing::warn!(
            ?error,
            "Codex discovery transport classified process launch failure"
        );
        CodexDiscoveryRunError::Launch
    }
}

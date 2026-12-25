use super::close::{RetainedProof, failure, prove_zero};
use crate::SqliteAdapterBatchJournal;
use crate::{AdapterBatchJournal, ProcessTreeControl, StdinTransport};
use sage_acp_core::TreeExit;
use sage_acp_store::CloseSessionCommand;

use super::{
    CloseError, CloseFailure, CompletedDriverParts, DriverError, HarnessProcess, WorkerZeroProof,
    ZeroProofOf,
};

pub(crate) struct ReusableCloseBeginState<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
> {
    parts: CompletedDriverParts<H, J>,
    command: CloseSessionCommand,
    close_committed: bool,
    stdin_closed: bool,
}

pub(crate) struct ReusableClosingState<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
> {
    candidate: ReusableCloseBeginState<H, J>,
}

pub(crate) struct ReusableZeroState<
    H: HarnessProcess,
    J: AdapterBatchJournal = SqliteAdapterBatchJournal,
> {
    candidate: ReusableCloseBeginState<H, J>,
    proof: Option<RetainedProof<ZeroProofOf<H>>>,
    receipt: WorkerZeroProof,
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ReusableCloseBeginState<H, J> {
    pub(crate) fn new(parts: CompletedDriverParts<H, J>, command: CloseSessionCommand) -> Self {
        Self {
            parts,
            command,
            close_committed: false,
            stdin_closed: false,
        }
    }

    pub(crate) fn command(&self) -> &CloseSessionCommand {
        &self.command
    }

    pub(crate) fn terminal_cursor(&self) -> &sage_acp_store::AdapterTurnCursor {
        self.parts.terminal_cursor()
    }

    pub(crate) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        self.parts.park_after_zero(token).await;
    }

    pub(crate) async fn begin_park(
        parts: CompletedDriverParts<H, J>,
    ) -> Result<ReusableClosingState<H, J>, Box<CloseFailure<Self>>> {
        let command = CloseSessionCommand {
            owner: parts.owner.clone(),
            expected_projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
            client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
            now_millis: sage_core::time::now_millis(),
        };
        Self {
            parts,
            command,
            close_committed: true,
            stdin_closed: false,
        }
        .begin()
        .await
    }

    pub(crate) async fn begin(
        mut self,
    ) -> Result<ReusableClosingState<H, J>, Box<CloseFailure<Self>>> {
        match self.end_session().await {
            Ok(()) => Ok(ReusableClosingState { candidate: self }),
            Err(error) => Err(failure(self, error)),
        }
    }

    async fn end_session(&mut self) -> Result<(), CloseError> {
        let parts = &mut self.parts;
        if self.command.owner != parts.owner {
            return Err(CloseError::Intent);
        }
        if !self.close_committed {
            let lease = parts.lease.as_mut().ok_or(DriverError::Tree)?;
            lease.close_session(self.command.clone()).await?;
            self.close_committed = true;
        }
        if !self.stdin_closed {
            parts.write_close_session();
            parts.transport.close();
            self.stdin_closed = true;
        }
        parts
            .control
            .request_graceful_termination(TreeExit::Cancelled)
            .map_err(|_| DriverError::Tree.into())
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ReusableClosingState<H, J> {
    pub(crate) fn terminal_cursor(&self) -> &sage_acp_store::AdapterTurnCursor {
        self.candidate.parts.terminal_cursor()
    }

    pub(crate) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        self.candidate.parts.park_after_zero(token).await;
    }

    pub(crate) fn converge_zero(
        self,
        token: u64,
    ) -> Result<ReusableZeroState<H, J>, Box<CloseFailure<Self>>> {
        let parts = &self.candidate.parts;
        match prove_zero(&parts.owner, &parts.control, token) {
            Ok((receipt, proof)) => Ok(ReusableZeroState {
                candidate: self.candidate,
                proof: Some(proof),
                receipt,
            }),
            Err(error) => Err(failure(self, error)),
        }
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal> ReusableZeroState<H, J> {
    pub(crate) fn receipt(&self) -> &WorkerZeroProof {
        &self.receipt
    }

    pub(crate) fn terminal_cursor(&self) -> &sage_acp_store::AdapterTurnCursor {
        self.candidate.parts.terminal_cursor()
    }

    pub(crate) async fn park_after_zero(&mut self, token: sage_acp_core::ZeroProcessToken) {
        self.candidate.parts.park_after_zero(token).await;
    }

    pub(crate) async fn park(mut self) -> Result<(), Box<CloseFailure<Self>>> {
        if self.terminal_cursor().state() != sage_acp_protocol::lifecycle::TurnState::Completed {
            return Err(failure(self, CloseError::Intent));
        }
        let Some(lease) = self.candidate.parts.lease.as_mut() else {
            return Err(failure(self, CloseError::Driver(DriverError::Tree)));
        };
        match RetainedProof::park(&mut self.proof, lease).await {
            Ok(()) => Ok(()),
            Err(error) => Err(failure(self, error)),
        }
    }

    pub(crate) async fn finalize(
        mut self,
        command: &CloseSessionCommand,
        receipt: &WorkerZeroProof,
    ) -> Result<(), Box<CloseFailure<Self>>> {
        if command != &self.candidate.command || receipt != &self.receipt {
            return Err(failure(self, CloseError::Intent));
        }
        let Some(lease) = self.candidate.parts.lease.as_mut() else {
            return Err(failure(self, CloseError::Driver(DriverError::Tree)));
        };
        match RetainedProof::finalize(&mut self.proof, lease, command).await {
            Ok(()) => Ok(()),
            Err(error) => Err(failure(self, error)),
        }
    }
}

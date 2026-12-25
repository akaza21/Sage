use super::close::{RetainedProof, failure};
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
            project_id: parts.owner.project_id.clone(),
            chat_id: parts.owner.chat_id.clone(),
            expected_projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
            client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
            session_id: parts.owner.session_id.clone(),
            runtime_epoch: parts.owner.runtime_epoch,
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
        if !self.command.is_for(&self.parts.owner) {
            return Err(failure(self, CloseError::Intent));
        }
        if !self.close_committed {
            let close_result = match self.parts.lease.as_mut() {
                Some(lease) => lease.close_session(self.command.clone()).await,
                None => return Err(failure(self, CloseError::Driver(DriverError::Tree))),
            };
            if let Err(error) = close_result {
                return Err(failure(self, error.into()));
            }
            self.close_committed = true;
        }
        if !self.stdin_closed {
            self.parts.write_close_session();
            self.parts.transport.close();
            self.stdin_closed = true;
        }
        if self
            .parts
            .control
            .request_graceful_termination(TreeExit::Cancelled)
            .is_err()
        {
            return Err(failure(self, CloseError::Driver(DriverError::Tree)));
        }
        Ok(ReusableClosingState { candidate: self })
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
        let receipt = match WorkerZeroProof::new(self.candidate.parts.owner.clone(), token) {
            Ok(receipt) => receipt,
            Err(error) => return Err(failure(self, error)),
        };
        let proof = match self.candidate.parts.control.wait_zero() {
            Ok((_exit, proof)) => proof,
            Err(_) => return Err(failure(self, CloseError::Driver(DriverError::Tree))),
        };
        Ok(ReusableZeroState {
            candidate: self.candidate,
            proof: Some(RetainedProof::Native(proof)),
            receipt,
        })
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

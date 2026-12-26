use std::sync::Arc;

use crate::service::{CodexSessionError, codex_operation::ActiveCodexOperation, live_lanes::Lane};
use sage_acp_runtime::{CoordinatorActivationJournal, RuntimeHost, ZeroProcessProof};

use super::{
    helpers::recovery_required,
    types::{ActivationAbortIntent, PendingCodexRecovery},
};

impl Lane<'_> {
    pub(super) fn recover_projection_authorities(
        &self,
        abort: &ActivationAbortIntent,
        journal: CoordinatorActivationJournal,
        token: sage_acp_core::ZeroProcessToken,
        host: Arc<RuntimeHost>,
        active: Option<ActiveCodexOperation>,
    ) -> CodexSessionError {
        drop(active);
        let _ = self.runtime.mark_recovery(&abort.owner);
        let lease = match journal.into_recovery_lease() {
            Ok(lease) => lease,
            Err(journal) => {
                self.retain_codex_recovery(PendingCodexRecovery::Journal {
                    abort: abort.clone(),
                    journal: *journal,
                    proof: token,
                    host: Some((host, true)),
                });
                return recovery_required("runner start kept the journal lease");
            }
        };
        let owner = abort.owner.clone();
        let Ok(proof) = ZeroProcessProof::from_supervisor(owner.clone(), &token) else {
            self.retain_codex_recovery(PendingCodexRecovery::ProjectionToken {
                owner,
                lease,
                token,
                host,
            });
            return recovery_required("runner start proof is foreign");
        };
        let _ = host.abandon_startup();
        self.retain_codex_recovery(PendingCodexRecovery::Projection {
            owner,
            lease,
            proof,
            host,
        });
        recovery_required("runner start left it unsettled")
    }
}

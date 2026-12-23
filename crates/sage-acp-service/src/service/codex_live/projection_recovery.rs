use std::sync::Arc;

use crate::service::{CodexSessionError, codex_operation::ActiveCodexOperation, live_lanes::Lane};
use sage_acp_runtime::{CoordinatorActivationJournal, RuntimeHost, ZeroProcessProof};
use sage_acp_store::ActivationAbortCategory;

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
    ) -> Result<(), CodexSessionError> {
        if let Some(active) = active {
            active.settle(Err(sage_binding_codex::CodexDiscoveryRunError::Cleanup));
        }
        let _ = self.runtime.mark_recovery(&abort.owner);
        let lease = match journal.into_recovery_lease() {
            Ok(lease) => lease,
            Err(journal) => {
                self.retain_codex_recovery(PendingCodexRecovery::Journal {
                    abort: abort.clone(),
                    category: ActivationAbortCategory::RuntimeHandoffFailure,
                    journal: *journal,
                    proof: token,
                    host: Some((host, true)),
                });
                return Err(recovery_required("runner start kept the journal lease"));
            }
        };
        let proof = match ZeroProcessProof::from_supervisor(abort.owner.clone(), &token) {
            Ok(proof) => proof,
            Err(_) => {
                self.retain_codex_recovery(PendingCodexRecovery::ProjectionToken {
                    owner: abort.owner.clone(),
                    lease,
                    token,
                    host,
                });
                return Err(recovery_required("runner start proof is foreign"));
            }
        };
        let _ = host.abandon_startup();
        self.retain_codex_recovery(PendingCodexRecovery::Projection {
            owner: abort.owner.clone(),
            lease,
            proof,
            host,
        });
        Err(recovery_required("runner start left it unsettled"))
    }
}

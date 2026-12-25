use sage_acp_core::ReleaseVersion;
use sage_acp_protocol::{contract::SafeText, scheduler::RuntimeOwner};
use sage_acp_store::ActivateSessionCommand;
use sage_binding_acp::OPENCODE_BINDING_ID;
use sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID;

use super::{super::AcpService, CodexSessionError, DurableSession, load_durable_session};

impl AcpService {
    pub(in crate::service) fn continue_head_session(
        &self,
        admitted: &crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
    ) -> Result<ActivateSessionCommand, CodexSessionError> {
        let identity = admitted.identity();
        let session = load_durable_session(
            &self.database,
            &command.owner.project_id,
            &command.owner.chat_id,
            &command.owner.session_id,
        )?;
        let continued = if session.state == "closed" {
            let head = sage_acp_store::load_unstarted_continuation(
                &self.database,
                command.owner.project_id.as_str(),
                command.owner.chat_id.as_str(),
                command.owner.session_id.as_str(),
            );
            match head.map_err(store_error)? {
                Some(linked) => linked,
                None => return Ok(command),
            }
        } else if continues_on_installed_copy(
            &session,
            admitted.binding_id(),
            identity.harness_version,
            identity.binding_digest_hex,
        ) && resumes_sessions(admitted)?
        {
            sage_acp_store::link_resumed_session(
                &self.database,
                sage_acp_store::ResumeEarlierSessionCommand {
                    project_id: command.owner.project_id.clone(),
                    chat_id: command.owner.chat_id.clone(),
                    expected_projection_revision: command.expected_projection_revision,
                    earlier_session_id: command.owner.session_id.clone(),
                    binding_digest: identity.binding_digest_hex.to_owned(),
                    harness_version: SafeText::new("harnessVersion", identity.harness_version)
                        .map_err(|_| CodexSessionError::Intent)?,
                    now_millis: command.now_millis,
                },
            )
            .map_err(store_error)?
        } else if restarts_after_undo(&self.database, &session, &command.owner.session_id)? {
            sage_acp_store::restart_undone_session(
                &self.database,
                sage_acp_store::RestartSessionCommand {
                    project_id: command.owner.project_id.clone(),
                    chat_id: command.owner.chat_id.clone(),
                    expected_projection_revision: command.expected_projection_revision,
                    session_id: command.owner.session_id.clone(),
                    now_millis: command.now_millis,
                },
            )
            .map_err(store_error)?
        } else {
            return Ok(command);
        };
        let runtime_epoch = next_runtime_epoch(&self.database, &continued.session_id)?;
        Ok(ActivateSessionCommand {
            expected_projection_revision: continued.projection_revision,
            owner: RuntimeOwner {
                session_id: continued.session_id,
                runtime_epoch,
                ..command.owner
            },
            ..command
        })
    }
}

pub(crate) fn store_error(error: sage_acp_store::StoreError) -> CodexSessionError {
    sage_acp_runtime::SessionCoordinatorError::from(sage_acp_runtime::JournalError::Store(error))
        .into()
}

pub(crate) fn next_runtime_epoch(
    database: &sage_db::database::Database,
    session: &sage_acp_protocol::contract::SageAgentSessionId,
) -> Result<sage_acp_protocol::contract::RuntimeEpoch, CodexSessionError> {
    let latest = sage_acp_store::session_max_runtime_epoch(database, session.as_str())
        .map_err(|_| CodexSessionError::Intent)?;
    latest
        .checked_add(1)
        .and_then(|next| u64::try_from(next).ok())
        .and_then(|next| sage_acp_protocol::contract::RuntimeEpoch::new(next).ok())
        .ok_or(CodexSessionError::Intent)
}

fn resumes_sessions(
    admitted: &crate::service::registry::AdmittedBindingRecord<'_>,
) -> Result<bool, CodexSessionError> {
    admitted
        .supported_capabilities()
        .map(|capabilities| capabilities.resume_session)
        .map_err(CodexSessionError::Binding)
}

/// A later release resumes a chat by the agent's own id. So does another copy of the same
/// OpenCode release. For other agents a new digest can also mean another config folder,
/// where the chat does not exist.
fn continues_on_installed_copy(
    session: &DurableSession,
    binding_id: &str,
    harness_version: &str,
    binding_digest: &str,
) -> bool {
    session.binding_id == binding_id
        && binding_id != CLAUDE_SDK_BINDING_ID
        && session.harness_version.as_deref().is_some_and(|stored| {
            precedes(stored, harness_version)
                || (binding_id == OPENCODE_BINDING_ID
                    && stored == harness_version
                    && !stored.is_empty()
                    && session.binding_digest != binding_digest)
        })
        && session.state == "ready"
        && session.residency == "cold"
        && session.external_session_id.is_some()
}

pub(super) fn restarts_after_undo(
    database: &sage_db::database::Database,
    session: &DurableSession,
    session_id: &sage_acp_protocol::contract::SageAgentSessionId,
) -> Result<bool, CodexSessionError> {
    if session.state != "ready" || session.residency != "cold" {
        return Ok(false);
    }
    let rewind = sage_acp_store::load_pending_thread_rewind(database, session_id.as_str())
        .map_err(store_error)?;
    Ok(rewind.is_some_and(|rewind| rewind.thread == sage_acp_store::UndoneThread::Restart))
}

fn precedes(earlier: &str, later: &str) -> bool {
    matches!(
        (ReleaseVersion::parse(earlier), ReleaseVersion::parse(later)),
        (Some(earlier), Some(later))
            if !earlier.is_prerelease() && !later.is_prerelease() && earlier < later
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_continues_on_another_copy_of_its_release_or_a_later_one() {
        let continues = |binding: &str, stored: &str, installed: &str, digest: &str| {
            let session = DurableSession {
                binding_id: binding.into(),
                binding_digest: "saved".into(),
                harness_version: Some(stored.into()),
                model_id: None,
                external_session_id: Some("thread".into()),
                resumed_thread: None,
                state: "ready".into(),
                residency: "cold".into(),
            };
            continues_on_installed_copy(&session, binding, installed, digest)
        };
        let open_code = OPENCODE_BINDING_ID;
        assert!(continues("codex", "0.180.0", "0.181.0", "saved"));
        assert!(!continues("codex", "0.180.0", "0.180.0", "other"));
        assert!(continues(open_code, "0.180.0", "0.180.0", "other"));
        assert!(!continues(open_code, "0.180.0", "0.180.0", "saved"));
        assert!(!continues(open_code, "0.180.0", "0.179.0", "other"));
        assert!(!continues(open_code, "", "", "other"));
    }
}

use sage_acp_core::ReleaseVersion;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{ActivateSessionCommand, DurableSessionRow, ReplaceParkedSessionCommand};
use sage_binding_acp::OPENCODE_BINDING_ID;
use sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID;

use super::{super::AcpService, CodexSessionError, load_durable_session};

impl AcpService {
    pub(in crate::service) fn continue_head_session(
        &self,
        admitted: &crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
    ) -> Result<ActivateSessionCommand, CodexSessionError> {
        let identity = admitted.identity();
        let session = load_durable_session(&self.database, &command.owner)?;
        let replacement = || {
            Ok::<_, CodexSessionError>(ReplaceParkedSessionCommand {
                project_id: command.owner.project_id.clone(),
                chat_id: command.owner.chat_id.clone(),
                expected_projection_revision: command.expected_projection_revision,
                session_id: command.owner.session_id.clone(),
                binding_digest: identity.binding_digest_hex.to_owned(),
                harness_version: super::recorded_version(identity.harness_version)?,
                now_millis: command.now_millis,
            })
        };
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
        } else if restarts_after_undo(&self.database, &session, &command.owner.session_id)? {
            sage_acp_store::restart_undone_session(&self.database, replacement()?)
                .map_err(store_error)?
        } else if continues_on_installed_copy(
            &session,
            admitted.binding_id(),
            identity.harness_version,
            identity.binding_digest_hex,
        ) && resumes_sessions(admitted)?
        {
            sage_acp_store::link_resumed_session(&self.database, replacement()?)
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
/// OpenCode release, and any copy of Claude Code, which replaces its own program when it
/// updates. For other agents a new digest can also mean another config folder, where the chat
/// does not exist.
fn continues_on_installed_copy(
    session: &DurableSessionRow,
    binding_id: &str,
    harness_version: &str,
    binding_digest: &str,
) -> bool {
    let keeps_a_thread = match session.state.as_str() {
        "ready" => session.external_session_id.is_some(),
        "created" => session.resumed_thread.is_some(),
        _ => false,
    };
    let other_copy = session.binding_digest != binding_digest;
    let installed_continues = match binding_id {
        CLAUDE_SDK_BINDING_ID => other_copy,
        _ => session.harness_version.as_deref().is_some_and(|stored| {
            precedes(stored, harness_version)
                || (binding_id == OPENCODE_BINDING_ID
                    && stored == harness_version
                    && !stored.is_empty()
                    && other_copy)
        }),
    };
    keeps_a_thread
        && session.residency == "cold"
        && installed_continues
        && super::is_same_agent(&session.binding_id, binding_id)
}

pub(super) fn restarts_after_undo(
    database: &sage_db::database::Database,
    session: &DurableSessionRow,
    session_id: &sage_acp_protocol::contract::SageAgentSessionId,
) -> Result<bool, CodexSessionError> {
    if session.state != "ready" || session.residency != "cold" {
        return Ok(false);
    }
    let rewind = sage_acp_store::load_pending_thread_rewind(database, session_id.as_str())
        .map_err(store_error)?;
    Ok(rewind.is_some_and(|rewind| rewind.thread == sage_acp_store::UndoneThread::Restart))
}

pub(super) fn precedes(earlier: &str, later: &str) -> bool {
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
        let mut session = DurableSessionRow {
            binding_id: String::new(),
            binding_digest: "saved".into(),
            harness_version: None,
            model_id: None,
            external_session_id: Some("thread".into()),
            resumed_thread: None,
            state: "ready".into(),
            residency: "cold".into(),
        };
        let open_code = OPENCODE_BINDING_ID;
        let claude = CLAUDE_SDK_BINDING_ID;
        for (binding, stored, installed, digest, continues) in [
            ("codex", "0.180.0", "0.181.0", "saved", true),
            ("codex", "0.180.0", "0.180.0", "other", false),
            (open_code, "0.180.0", "0.180.0", "other", true),
            (open_code, "0.180.0", "0.180.0", "saved", false),
            (open_code, "0.180.0", "0.179.0", "other", false),
            (open_code, "", "", "other", false),
            (claude, "2.1.358", "2.1.359", "other", true),
            (claude, "2.1.359", "2.1.359", "other", true),
            (claude, "2.1.359", "2.1.358", "other", true),
            (claude, "2.1.359", "2.1.359", "saved", false),
        ] {
            session.binding_id = binding.into();
            session.harness_version = Some(stored.into());
            let found = continues_on_installed_copy(&session, binding, installed, digest);
            assert_eq!(found, continues, "{binding} {stored} {installed} {digest}");
        }
    }

    #[test]
    fn a_claude_chat_goes_on_after_each_update_without_the_turn_you_undid() {
        use crate::test_support::turn_undo_fixture::{CAPABILITIES, Fixture};
        use sage_acp_protocol::contract::{ClientIntentId, SageTurnId};
        use sage_acp_store::{TurnUndoneCommand, record_turn_undone};

        for (turns, cut_at, resumed, versions) in [
            (
                vec!["turn-1", "turn-2"],
                Some("reply-1"),
                Some("thread-a"),
                vec!["2.1.358", "2.1.359"],
            ),
            (vec!["turn-1"], None, None, vec!["2.1.358"]),
        ] {
            let fixture = Fixture::new(CLAUDE_SDK_BINDING_ID, CAPABILITIES);
            for (ordinal, turn) in (0..).zip(&turns) {
                fixture.turn(turn, ordinal);
            }
            let undone = TurnUndoneCommand {
                owner: fixture.owner(),
                turn_id: SageTurnId::parse(*turns.last().unwrap()).unwrap(),
                rewind_turns: Vec::new(),
                harness_reverted: false,
                cut_at: cut_at.map(str::to_owned),
                now_millis: 50,
            };
            record_turn_undone(&fixture.database, &undone).unwrap();

            let service = AcpService::new(fixture.database.clone()).unwrap();
            let binding = sage_acp_protocol::intent::BindingId::new("id", CLAUDE_SDK_BINDING_ID);
            let binding = binding.unwrap();
            let program = fixture
                .root
                .join(format!("claude{}", std::env::consts::EXE_SUFFIX));
            let mut owner = fixture.owner();
            for version in versions {
                std::fs::write(&program, version).unwrap();
                let registration = service.binding_registry().claude_sdk_admission();
                registration.apply_discovery(Some(&sage_acp_core::InstalledHarness {
                    id: "claude-code",
                    executable: program.clone(),
                    version: Some(version.into()),
                }));
                let admitted = service.resolve_session_binding(&binding).unwrap();
                owner.runtime_epoch =
                    next_runtime_epoch(&service.database, &owner.session_id).unwrap();
                let command = ActivateSessionCommand {
                    owner,
                    expected_projection_revision: fixture.revision(),
                    client_intent_id: ClientIntentId::new(),
                    artifact_digest: admitted.identity().artifact_digest.to_owned(),
                    now_millis: 60,
                };
                owner = service
                    .continue_head_session(&admitted, command)
                    .unwrap()
                    .owner;

                let head = load_durable_session(&service.database, &owner).unwrap();
                assert_eq!(head.binding_digest, admitted.identity().binding_digest_hex);
                assert_eq!(head.harness_version.as_deref(), Some(version));
                assert_eq!(head.resumed_thread.as_deref(), resumed);
                let cut = super::super::pending_cut(&service.database, &owner).unwrap();
                assert_eq!(cut.as_deref(), cut_at);
            }
        }
    }
}

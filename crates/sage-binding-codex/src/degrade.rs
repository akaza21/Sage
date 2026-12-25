use sage_acp_core::ReleaseVersion;
use sage_acp_protocol::{
    contract::{RequiredText, SchemaVersionV1},
    intent::CapabilitySnapshotV1,
};
use sage_domain::harness::HarnessCharacterisation;

use super::manifest::CuratedCapabilityCeiling;
#[cfg(test)]
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;

const VERSION_TOKEN_BYTES_MAX: usize = 32;
#[derive(Debug, Clone, Copy, Default)]
struct OptionalCapabilities {
    resume_session: bool,
    load_session: bool,
    close_session: bool,
    cancel: bool,
    active_turn_steer: bool,
    model_list: bool,
    child_conversation_projection: bool,
    child_transcript_read: bool,
    collaboration_event_projection: bool,
    fork_at: bool,
    native_session_compact: bool,
    native_session_import: bool,
    native_review: bool,
    native_background_terminals: bool,
    goals: bool,
}

const PROVEN_OPTIONAL_CAPABILITIES: OptionalCapabilities = OptionalCapabilities {
    resume_session: true,
    load_session: false,
    close_session: false,
    cancel: true,
    active_turn_steer: true,
    model_list: true,
    child_conversation_projection: false,
    child_transcript_read: true,
    collaboration_event_projection: false,
    fork_at: true,
    native_session_compact: true,
    native_session_import: true,
    native_review: true,
    native_background_terminals: true,
    goals: true,
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct ObservedBuild<'a> {
    pub reported_version: &'a str,
    pub characterisation: HarnessCharacterisation,
}

fn observed_protocol_identity(reported_version: &str) -> String {
    let token = observed_version(reported_version).unwrap_or("unreadable");
    format!("codex-app-server-observed-{token}")
}

fn observed_version(reported_version: &str) -> Option<&str> {
    reported_version
        .split_ascii_whitespace()
        .next_back()
        .filter(|token| {
            token.len() <= VERSION_TOKEN_BYTES_MAX && ReleaseVersion::parse(token).is_some()
        })
}

fn observed_capability_evidence(build: ObservedBuild<'_>) -> OptionalCapabilities {
    if build.characterisation.runs_tested_features()
        && sage_acp_protocol::codex_compatibility::codex_build_policy(build.reported_version)
            .session_extensions
    {
        PROVEN_OPTIONAL_CAPABILITIES
    } else {
        OptionalCapabilities::default()
    }
}

fn codex_rewind() -> sage_acp_protocol::intent::RewindCapability {
    use sage_acp_protocol::intent::{RewindCapability, RewindEffects, RewindTargets};
    RewindCapability {
        effects: RewindEffects {
            conversation: true,
            files: false,
            file_preview: false,
        },
        targets: RewindTargets::AnyTurn,
        fork_at: true,
        on_resume: false,
        runtime_checkpoint: true,
        fork_latest: false,
    }
}

fn managed_capability_evidence(ceiling: &CuratedCapabilityCeiling) -> OptionalCapabilities {
    let pinned =
        ceiling.protocol_identity == sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY;
    OptionalCapabilities {
        resume_session: ceiling.resume_session,
        load_session: ceiling.load_session,
        close_session: ceiling.close_session,
        cancel: ceiling.cancel,
        active_turn_steer: true,
        model_list: ceiling.model_list,
        child_conversation_projection: ceiling.child_conversation_projection,
        child_transcript_read: true,
        collaboration_event_projection: ceiling.collaboration_event_projection,
        fork_at: pinned,
        native_session_compact: pinned,
        native_session_import: false,
        native_review: pinned,
        native_background_terminals: pinned,
        goals: pinned,
    }
}

pub(crate) fn projected_capabilities(
    ceiling: &CuratedCapabilityCeiling,
    observed: Option<ObservedBuild<'_>>,
) -> Result<(CapabilitySnapshotV1, bool), ProjectionUnavailable> {
    if !(ceiling.new_session && ceiling.prompt && ceiling.cancel && ceiling.close_session) {
        return Err(ProjectionUnavailable::MandatorySessionCore);
    }
    let (identity, optional) = match observed {
        None => (
            ceiling.protocol_identity.clone(),
            managed_capability_evidence(ceiling),
        ),
        Some(build) => (
            observed_protocol_identity(build.reported_version),
            observed_capability_evidence(build),
        ),
    };
    let snapshot = CapabilitySnapshotV1 {
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new("protocolVersion", &identity)
            .map_err(|_| ProjectionUnavailable::Identity)?,
        new_session: ceiling.new_session,
        prompt: ceiling.prompt,
        cancel: optional.cancel,
        close_session: optional.close_session,
        resume_session: optional.resume_session,
        load_session: optional.load_session,
        child_conversation_projection: optional.child_conversation_projection,
        collaboration_event_projection: optional.collaboration_event_projection,
        rewind: if optional.fork_at {
            codex_rewind()
        } else {
            Default::default()
        },
        native_session_compact: optional.native_session_compact,
        native_session_import: optional.native_session_import,
        native_review: optional.native_review,
        native_background_terminals: optional.native_background_terminals,
        background_task_output_read: optional.native_background_terminals,
        goal: if optional.goals {
            sage_acp_protocol::intent::GoalCapabilities {
                observes: true,
                pause: true,
                clear: true,
                ..Default::default()
            }
        } else {
            Default::default()
        },
        active_turn_steer: optional.active_turn_steer,
        child_transcript_read: optional.child_transcript_read,
        permission_reject_reason: false,
        model_change_during_turn: optional.model_list,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: true,
        prompt_images: true,
        config_count: 0,
    };
    Ok((snapshot, optional.model_list))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProjectionUnavailable {
    #[error("the projected Codex protocol identity is not representable")]
    Identity,
    #[error("the projected Codex capability ceiling omits a mandatory session operation")]
    MandatorySessionCore,
}

#[cfg(test)]
mod tests {
    use super::super::manifest::pinned_capability_ceiling;
    use super::*;
    use HarnessCharacterisation::{Characterised, NewerThanTested, Uncharacterised};
    use sage_acp_protocol::codex_protocol::{OBSERVED_PROTOCOL_IDENTITY, PINNED_PROTOCOL_IDENTITY};

    #[test]
    fn an_observed_build_offers_optional_features_only_when_its_release_proves_them() {
        let pinned = format!("codex-cli {PINNED_CODEX_VERSION}");
        let unreadable = format!("{PINNED_CODEX_VERSION}\u{7}");
        for (reported_version, characterisation, identity, proven) in [
            (
                pinned.as_str(),
                Characterised,
                OBSERVED_PROTOCOL_IDENTITY,
                true,
            ),
            (
                "codex-cli 0.175.0",
                NewerThanTested,
                "codex-app-server-observed-0.175.0",
                true,
            ),
            (&pinned, Uncharacterised, OBSERVED_PROTOCOL_IDENTITY, false),
            (
                "codex-cli 0.147.0",
                Characterised,
                "codex-app-server-observed-0.147.0",
                false,
            ),
            (
                &unreadable,
                Uncharacterised,
                "codex-app-server-observed-unreadable",
                false,
            ),
        ] {
            let build = ObservedBuild {
                reported_version,
                characterisation,
            };
            let (snapshot, models) =
                projected_capabilities(&pinned_capability_ceiling(), Some(build)).unwrap();
            assert_eq!(snapshot.protocol_version.as_str(), identity);
            assert!(snapshot.new_session && snapshot.prompt, "{build:?}");
            for optional in [
                snapshot.cancel,
                snapshot.resume_session,
                snapshot.active_turn_steer,
                snapshot.child_transcript_read,
                snapshot.rewind.fork_at,
                snapshot.native_session_import,
                models,
            ] {
                assert_eq!(optional, proven, "{build:?}: {snapshot:?}");
            }
            assert!(!snapshot.close_session && !snapshot.load_session);
        }
    }

    #[test]
    fn a_managed_build_forks_only_at_the_pin_and_needs_the_session_core() {
        let mut ceiling = pinned_capability_ceiling();
        for (identity, forks) in [
            (PINNED_PROTOCOL_IDENTITY, true),
            ("codex-app-server-0.147.0-00000000", false),
        ] {
            ceiling.protocol_identity = identity.into();
            let (managed, _) = projected_capabilities(&ceiling, None).unwrap();
            assert_eq!(managed.protocol_version.as_str(), identity);
            assert!(managed.active_turn_steer && managed.child_transcript_read);
            assert_eq!(managed.rewind.fork_at, forks, "{identity}");
            assert!(!managed.native_session_import, "{identity}");
        }
        ceiling.close_session = false;
        assert_eq!(
            projected_capabilities(&ceiling, None),
            Err(ProjectionUnavailable::MandatorySessionCore)
        );
    }
}

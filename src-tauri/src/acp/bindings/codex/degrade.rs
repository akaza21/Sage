use crate::acp::bindings::{characterisation::Characterisation, release_version::ReleaseVersion};
use sage_acp_protocol::{
    contract::{RequiredText, SchemaVersionV1},
    intent::CapabilitySnapshotV1,
};

use super::manifest::CuratedCapabilityCeiling;
#[cfg(any(test, all(windows, feature = "acp-fixture")))]
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
use sage_acp_protocol::pinned_codex_version;

const VERSION_TOKEN_BYTES_MAX: usize = 32;
/// The desktop fixture replays the observed pinned wire, so its sessions carry
/// the pinned capability evidence under their own name.
const DESKTOP_FIXTURE_PROTOCOL_IDENTITY: &str =
    concat!("codex-app-server-desktop-fixture-", pinned_codex_version!());

pub(crate) fn is_desktop_fixture_protocol(identity: &str) -> bool {
    cfg!(all(windows, feature = "acp-fixture", debug_assertions))
        && identity == DESKTOP_FIXTURE_PROTOCOL_IDENTITY
}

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
    // `thread/fork` params and response are pinned from the generated
    // schema (testdata/acp/codex/observed-fork-schema.json).
    fork_at: true,
    // `thread/compact/start` and `review/start` are pinned from the
    // same generated schema.
    native_session_compact: true,
    // `thread/list` and paged `thread/turns/list` are pinned from the
    // same generated schema.
    native_session_import: true,
    native_review: true,
    // `thread/backgroundTerminals/*` are pinned from the same schema.
    native_background_terminals: true,
    goals: true,
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct ObservedBuild<'a> {
    pub(crate) reported_version: &'a str,
    pub(crate) characterisation: Characterisation,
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

/// Capabilities come from the same wire proof as access modes and goals.
fn observed_capability_evidence(build: ObservedBuild<'_>) -> OptionalCapabilities {
    if build.characterisation.runs_tested_features()
        && sage_acp_protocol::codex_compatibility::observed_capabilities(build.reported_version)
            .session_extensions
    {
        PROVEN_OPTIONAL_CAPABILITIES
    } else {
        OptionalCapabilities::default()
    }
}

/// Every build admitted here (pinned or schema-proven, 0.167.0 on) declares
/// `thread/revert` and `thread/fork` with `beforeTurnId`, which cut before
/// any Turn by its native id. A build is proven only if it accepts every sent
/// shape, both of these included (`sent-requests.json`).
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
        // The managed home is Sage's own, so it holds no CLI sessions.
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
        // Sage serves a terminal's output from the command row it stored.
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
        // Codex's decline decisions carry no text (app-server schema).
        permission_reject_reason: false,
        // The model is a per-turn parameter of `turn/start`.
        model_change_during_turn: optional.model_list,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: true,
        prompt_images: true,
        config_count: 0,
    };
    Ok((snapshot, optional.model_list))
}

#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub(crate) fn projected_desktop_fixture_capabilities(
    ceiling: &CuratedCapabilityCeiling,
) -> Result<CapabilitySnapshotV1, ProjectionUnavailable> {
    let (mut snapshot, _) = projected_capabilities(
        ceiling,
        Some(ObservedBuild {
            reported_version: PINNED_CODEX_VERSION,
            characterisation: Characterisation::Characterised,
        }),
    )?;
    snapshot.protocol_version =
        RequiredText::new("protocolVersion", DESKTOP_FIXTURE_PROTOCOL_IDENTITY)
            .map_err(|_| ProjectionUnavailable::Identity)?;
    Ok(snapshot)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ProjectionUnavailable {
    #[error("the projected Codex protocol identity is not representable")]
    Identity,
    #[error("the projected Codex capability ceiling omits a mandatory session operation")]
    MandatorySessionCore,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::codex_protocol::OBSERVED_PROTOCOL_IDENTITY;

    fn observed_pinned_version() -> String {
        format!("codex-cli {PINNED_CODEX_VERSION}")
    }

    fn pinned() -> CuratedCapabilityCeiling {
        CuratedCapabilityCeiling {
            protocol_identity: sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY.into(),
            new_session: true,
            resume_session: true,
            load_session: true,
            close_session: true,
            prompt: true,
            cancel: true,
            model_list: true,
            child_conversation_projection: true,
            collaboration_event_projection: true,
        }
    }

    #[test]
    fn an_observed_build_never_borrows_the_pinned_protocol_identity() {
        let (snapshot, _) = projected_capabilities(
            &pinned(),
            Some(ObservedBuild {
                reported_version: &observed_pinned_version(),
                characterisation: Characterisation::Characterised,
            }),
        )
        .unwrap();
        assert_eq!(
            snapshot.protocol_version.as_str(),
            OBSERVED_PROTOCOL_IDENTITY
        );
        assert_ne!(
            snapshot.protocol_version.as_str(),
            sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY
        );
    }

    #[test]
    fn managed_pin_admits_steer_and_child_transcript_after_exact_pin_admission() {
        let (snapshot, models) = projected_capabilities(&pinned(), None).unwrap();
        assert_eq!(
            snapshot.protocol_version.as_str(),
            sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY
        );
        assert!(models);
        assert!(snapshot.resume_session && snapshot.collaboration_event_projection);
        assert!(snapshot.active_turn_steer);
        assert!(snapshot.child_transcript_read);
    }

    #[test]
    fn an_uncharacterised_build_can_start_and_prompt_without_claiming_cancel_or_close() {
        let (snapshot, models) = projected_capabilities(
            &pinned(),
            Some(ObservedBuild {
                reported_version: "0.999.0",
                characterisation: Characterisation::Uncharacterised,
            }),
        )
        .unwrap();
        assert!(snapshot.new_session && snapshot.prompt);
        assert!(!snapshot.cancel);
        assert!(!snapshot.close_session);
        assert!(!snapshot.resume_session);
        assert!(!snapshot.load_session);
        assert!(!snapshot.child_conversation_projection);
        assert!(!snapshot.collaboration_event_projection);
        assert!(!snapshot.child_transcript_read);
        assert!(!models);
        assert_eq!(
            snapshot.protocol_version.as_str(),
            "codex-app-server-observed-0.999.0"
        );
    }

    #[test]
    fn a_capability_ceiling_without_the_mandatory_session_core_is_refused() {
        let mut ceiling = pinned();
        ceiling.close_session = false;
        assert_eq!(
            projected_capabilities(&ceiling, None),
            Err(ProjectionUnavailable::MandatorySessionCore)
        );
    }

    #[test]
    fn observed_pinned_build_projects_only_its_live_evidence() {
        let (snapshot, models) = projected_capabilities(
            &pinned(),
            Some(ObservedBuild {
                reported_version: &observed_pinned_version(),
                characterisation: Characterisation::Characterised,
            }),
        )
        .unwrap();
        assert!(snapshot.new_session && snapshot.prompt);
        assert!(snapshot.cancel);
        assert!(snapshot.active_turn_steer);
        assert!(!snapshot.close_session);
        assert!(snapshot.resume_session);
        assert!(!snapshot.load_session);
        assert!(!snapshot.child_conversation_projection);
        assert!(!snapshot.collaboration_event_projection);
        assert!(snapshot.child_transcript_read);
        assert!(snapshot.rewind.fork_at && snapshot.native_session_import);
        assert!(models);
    }

    #[test]
    fn native_fork_is_admitted_only_for_the_pinned_or_characterised_pinned_build() {
        let (managed, _) = projected_capabilities(&pinned(), None).unwrap();
        assert!(managed.rewind.fork_at && !managed.native_session_import);
        let mut other = pinned();
        other.protocol_identity = "codex-app-server-0.147.0-00000000".into();
        let (unpinned, _) = projected_capabilities(&other, None).unwrap();
        assert!(!unpinned.rewind.fork_at && !unpinned.native_session_import);
        for (reported, characterisation) in [
            (observed_pinned_version(), Characterisation::Uncharacterised),
            (
                "codex-cli 0.147.0".to_owned(),
                Characterisation::Characterised,
            ),
        ] {
            let (observed, _) = projected_capabilities(
                &pinned(),
                Some(ObservedBuild {
                    reported_version: &reported,
                    characterisation,
                }),
            )
            .unwrap();
            assert!(
                !observed.rewind.fork_at && !observed.native_session_import,
                "{reported}"
            );
        }
    }

    #[test]
    fn a_schema_proven_observed_release_gets_the_full_optional_capabilities() {
        let (tested, tested_models) = projected_capabilities(
            &pinned(),
            Some(ObservedBuild {
                reported_version: &observed_pinned_version(),
                characterisation: Characterisation::Characterised,
            }),
        )
        .unwrap();
        for later in [
            "codex-cli 0.167.0",
            "codex-cli 0.167.1",
            "codex-cli 0.170.0",
        ] {
            let (snapshot, models) = projected_capabilities(
                &pinned(),
                Some(ObservedBuild {
                    reported_version: later,
                    characterisation:
                        crate::acp::bindings::characterisation::codex_characterisation(later),
                }),
            )
            .unwrap();
            assert_eq!(
                snapshot.protocol_version.as_str(),
                format!(
                    "codex-app-server-observed-{}",
                    later.split_ascii_whitespace().next_back().unwrap()
                )
            );
            let mut same_features = snapshot.clone();
            same_features.protocol_version = tested.protocol_version.clone();
            assert_eq!(same_features, tested);
            assert_eq!(models, tested_models);
            assert!(snapshot.cancel && snapshot.resume_session && snapshot.rewind.fork_at);
        }
    }

    #[test]
    fn observed_0145_without_live_optional_evidence_keeps_only_the_session_core() {
        let (snapshot, models) = projected_capabilities(
            &pinned(),
            Some(ObservedBuild {
                reported_version: "codex-cli 0.145.0",
                characterisation: Characterisation::Uncharacterised,
            }),
        )
        .unwrap();
        assert!(snapshot.new_session && snapshot.prompt);
        assert!(!snapshot.cancel);
        assert!(!snapshot.active_turn_steer);
        assert!(!snapshot.close_session);
        assert!(!snapshot.resume_session);
        assert!(!snapshot.load_session);
        assert!(!snapshot.child_conversation_projection);
        assert!(!snapshot.collaboration_event_projection);
        assert!(!snapshot.child_transcript_read);
        assert!(!snapshot.rewind.fork_at);
        assert!(!models);
    }

    #[test]
    fn only_the_debug_desktop_fixture_identity_counts_as_the_fixture_protocol() {
        assert!(!is_desktop_fixture_protocol(OBSERVED_PROTOCOL_IDENTITY));
        assert!(!is_desktop_fixture_protocol(
            "codex-app-server-desktop-fixture-0.147.0"
        ));
        assert_eq!(
            is_desktop_fixture_protocol(DESKTOP_FIXTURE_PROTOCOL_IDENTITY),
            cfg!(all(windows, feature = "acp-fixture", debug_assertions))
        );
    }

    #[test]
    fn an_unreadable_version_is_named_as_unreadable_rather_than_guessed() {
        let with_control = format!("{PINNED_CODEX_VERSION}\u{7}");
        for reported in ["", "   ", &with_control, &"9".repeat(64)] {
            let (snapshot, _) = projected_capabilities(
                &pinned(),
                Some(ObservedBuild {
                    reported_version: reported,
                    characterisation: Characterisation::Uncharacterised,
                }),
            )
            .unwrap();
            assert_eq!(
                snapshot.protocol_version.as_str(),
                "codex-app-server-observed-unreadable"
            );
        }
    }
}

use sage_acp_core::ReleaseVersion;
use sage_acp_protocol::{
    codex_compatibility::{CodexCapabilities, codex_build_policy},
    contract::{ContractError, RequiredText},
    intent::{
        CapabilitySnapshotV1, GoalCapabilities, RewindCapability, RewindEffects, RewindTargets,
    },
};
use sage_domain::harness::HarnessCharacterisation;

const VERSION_TOKEN_BYTES_MAX: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ObservedBuild {
    pub(crate) version: String,
    pub(crate) characterisation: HarnessCharacterisation,
}

impl ObservedBuild {
    pub(crate) fn policy(&self) -> CodexCapabilities {
        if self.characterisation.runs_tested_features() {
            codex_build_policy(&self.version)
        } else {
            CodexCapabilities::default()
        }
    }

    pub(crate) fn capabilities(&self) -> Result<CapabilitySnapshotV1, ContractError> {
        let policy = self.policy();
        let proven = policy.session_extensions;
        Ok(CapabilitySnapshotV1 {
            new_session: true,
            prompt: true,
            cancel: proven,
            resume_session: proven,
            rewind: if proven { REWIND } else { Default::default() },
            native_session_compact: proven,
            native_session_import: proven,
            native_review: proven,
            native_background_terminals: proven,
            background_task_output_read: proven,
            goal: GoalCapabilities {
                observes: policy.goals,
                pause: policy.goals,
                clear: policy.goals,
                ..Default::default()
            },
            active_turn_steer: proven,
            child_transcript_read: proven,
            model_change_during_turn: proven,
            prompt_resources: true,
            prompt_images: true,
            ..CapabilitySnapshotV1::new(self.protocol_identity()?)
        })
    }

    fn protocol_identity<const MAX: usize>(&self) -> Result<RequiredText<MAX>, ContractError> {
        let token = (self.version.split_ascii_whitespace().next_back())
            .filter(|token| token.len() <= VERSION_TOKEN_BYTES_MAX)
            .filter(|token| ReleaseVersion::parse(token).is_some())
            .unwrap_or("unreadable");
        RequiredText::new(
            "protocolVersion",
            format!("codex-app-server-observed-{token}"),
        )
    }
}

const REWIND: RewindCapability = RewindCapability {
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
};

#[cfg(test)]
mod tests {
    use super::*;
    use HarnessCharacterisation::{Characterised, NewerThanTested, Uncharacterised};
    use sage_acp_protocol::codex_protocol::{OBSERVED_PROTOCOL_IDENTITY, PINNED_CODEX_VERSION};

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
                version: reported_version.into(),
                characterisation,
            };
            let snapshot = build.capabilities().unwrap();
            assert_eq!(snapshot.protocol_version.as_str(), identity);
            assert!(snapshot.new_session && snapshot.prompt, "{build:?}");
            for optional in [
                snapshot.cancel,
                snapshot.resume_session,
                snapshot.active_turn_steer,
                snapshot.child_transcript_read,
                snapshot.rewind.fork_at,
                snapshot.native_session_import,
                snapshot.model_change_during_turn,
            ] {
                assert_eq!(optional, proven, "{build:?}: {snapshot:?}");
            }
            assert!(!snapshot.close_session && !snapshot.load_session);
        }
    }
}

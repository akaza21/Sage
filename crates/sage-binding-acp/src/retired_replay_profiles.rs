use super::{
    profile::{StandardAcpClientCapabilities, StandardAcpProfile, profile_for},
    surface::UnmappedUpdate,
};

const CLAUDE_VENDOR_UPDATES: &[(&str, UnmappedUpdate)] = &[
    (
        "claude_nested_transcript",
        UnmappedUpdate::Surfaced(
            "Nested Claude transcript metadata is display-only and is not admitted as transcript authority",
        ),
    ),
    (
        "async_task_spawned",
        UnmappedUpdate::Surfaced(
            "Claude spawned a background task; Sage models collaboration through activities and does not adopt an unproven task identity",
        ),
    ),
    (
        "async_task_progress",
        UnmappedUpdate::Surfaced(
            "Claude reported progress for a background task Sage did not adopt",
        ),
    ),
    (
        "async_task_state_update",
        UnmappedUpdate::Surfaced(
            "Claude reported a state change for a background task Sage did not adopt",
        ),
    ),
    (
        "subagent_spawned",
        UnmappedUpdate::Surfaced(
            "Claude spawned a subagent; Sage models collaboration through activities and does not adopt an unproven subagent identity",
        ),
    ),
    (
        "subagent_state_update",
        UnmappedUpdate::Surfaced(
            "Claude reported a state change for a subagent Sage did not adopt",
        ),
    ),
];

const RETIRED_PROFILES: &[StandardAcpProfile] = &[
    StandardAcpProfile {
        harness_id: "claude-code",
        binding_id: "claude-agent-acp",
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        other_tool_label: "Claude tool",
        task_tool_lifecycle: true,
        vendor_updates: CLAUDE_VENDOR_UPDATES,
        remediation: "Retry first: Claude Code reads its sign-in again for each request. If it fails again, run claude auth login.",
        agent_label: "Claude",
        refusal_label: "Claude Code",
        ..StandardAcpProfile::PLAIN
    },
    StandardAcpProfile {
        harness_id: "gemini-cli",
        binding_id: "gemini-cli-acp",
        fixed_args: &["--experimental-acp"],
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        other_tool_label: "Gemini tool",
        remediation: "Sign in by running gemini, or set GOOGLE_CLOUD_PROJECT before starting Sage if the account is a Google Workspace account.",
        agent_label: "Gemini CLI",
        refusal_label: "Gemini CLI",
        ..StandardAcpProfile::PLAIN
    },
    StandardAcpProfile {
        harness_id: "cursor-agent",
        binding_id: "cursor-agent-acp",
        fixed_args: &["acp"],
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        other_tool_label: "Cursor tool",
        remediation: "Sign in by running cursor-agent login.",
        agent_label: "Cursor Agent",
        refusal_label: "Cursor",
        ..StandardAcpProfile::PLAIN
    },
];

pub(super) fn replay_profile(harness_id: &str) -> Option<&'static StandardAcpProfile> {
    profile_for(harness_id).or_else(|| {
        RETIRED_PROFILES
            .iter()
            .find(|profile| profile.harness_id == harness_id)
    })
}

#[test]
fn retired_profiles_are_not_offered_as_curated_bindings() {
    for profile in RETIRED_PROFILES {
        assert!(
            profile_for(profile.harness_id).is_none(),
            "{}",
            profile.harness_id
        );
    }
}

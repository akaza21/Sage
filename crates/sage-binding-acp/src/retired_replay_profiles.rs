use super::{
    profile::{
        StandardAcpCapabilityCeiling, StandardAcpClientCapabilities, StandardAcpLaunchPolicy,
        StandardAcpProfile, StandardAcpVersionShape, profile_for,
    },
    surface::UnmappedUpdate,
};

const GEMINI_PASSTHROUGH_ENV: &[&str] = &[
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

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

const GEMINI_VENDOR_UPDATES: &[(&str, UnmappedUpdate)] = &[];

const CURSOR_VENDOR_UPDATES: &[(&str, UnmappedUpdate)] = &[];

const RETIRED_PROFILES: &[StandardAcpProfile] = &[
    StandardAcpProfile {
        harness_id: "claude-code",
        binding_id: "claude-agent-acp",
        fixed_args: &[],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DottedNumeric,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        package_manifest: None,
        other_tool_label: "Claude tool",
        task_tool_lifecycle: true,
        vendor_updates: CLAUDE_VENDOR_UPDATES,
        passthrough_env: &[],
        launch_env: &[],
        remediation: "Retry first: Claude Code reads its sign-in again for each request. If it fails again, run claude auth login.",
        agent_label: "Claude",
        refusal_label: "Claude Code",
        session_mode: None,
        launch_policy: StandardAcpLaunchPolicy::Inherit,
        elicitation: false,
        authenticate_on_auth_required: false,
        close_characterised: true,
        http_mcp_arg: None,
        sandbox_arg: None,
        add_dir_arg: None,
        full_access_arg: None,
        always_allow_warning_key: None,
        mode_governed_access: false,
        own_files_dir: None,
        accept_session_info_title: true,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
    StandardAcpProfile {
        harness_id: "gemini-cli",
        binding_id: "gemini-cli-acp",
        fixed_args: &["--experimental-acp"],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DottedNumeric,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        package_manifest: None,
        other_tool_label: "Gemini tool",
        task_tool_lifecycle: false,
        vendor_updates: GEMINI_VENDOR_UPDATES,
        passthrough_env: GEMINI_PASSTHROUGH_ENV,
        launch_env: &[],
        remediation: "Sign in by running gemini, or set GOOGLE_CLOUD_PROJECT before starting Sage if the account is a Google Workspace account.",
        agent_label: "Gemini CLI",
        refusal_label: "Gemini CLI",
        session_mode: None,
        launch_policy: StandardAcpLaunchPolicy::Inherit,
        elicitation: false,
        authenticate_on_auth_required: false,
        close_characterised: true,
        http_mcp_arg: None,
        sandbox_arg: None,
        add_dir_arg: None,
        full_access_arg: None,
        always_allow_warning_key: None,
        mode_governed_access: false,
        own_files_dir: None,
        accept_session_info_title: true,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
    StandardAcpProfile {
        harness_id: "cursor-agent",
        binding_id: "cursor-agent-acp",
        fixed_args: &["acp"],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DottedNumeric,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        package_manifest: None,
        other_tool_label: "Cursor tool",
        task_tool_lifecycle: false,
        vendor_updates: CURSOR_VENDOR_UPDATES,
        passthrough_env: &[],
        launch_env: &[],
        remediation: "Sign in by running cursor-agent login.",
        agent_label: "Cursor Agent",
        refusal_label: "Cursor",
        session_mode: None,
        launch_policy: StandardAcpLaunchPolicy::Inherit,
        elicitation: false,
        authenticate_on_auth_required: false,
        close_characterised: true,
        http_mcp_arg: None,
        sandbox_arg: None,
        add_dir_arg: None,
        full_access_arg: None,
        always_allow_warning_key: None,
        mode_governed_access: false,
        own_files_dir: None,
        accept_session_info_title: true,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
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

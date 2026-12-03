#[cfg(test)]
use crate::harness_discovery::{KnownHarnessSignIn, known_harness_spec};

use super::surface::UnmappedUpdate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandardAcpLaunch {
    NodeEntrypoint,
    DirectExecutable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandardAcpVersionShape {
    DottedNumeric,
    DateBuild,
    /// A user-defined agent: Sage never runs it to read a version, so the
    /// admitted version is empty.
    Unprobed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandardAcpLaunchPolicy {
    Inherit,
    /// OpenCode reads its permission policy from `OPENCODE_CONFIG_CONTENT`;
    /// Sage pins every non-read action to `ask`.
    OpenCodeAskConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StandardAcpClientCapabilities {
    pub(crate) read_text_file: bool,
    pub(crate) write_text_file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StandardAcpCapabilityCeiling {
    pub(crate) resume_session: bool,
    pub(crate) load_session: bool,
    pub(crate) native_session_import: bool,
    pub(crate) native_session_compact: bool,
    pub(crate) goal_set: bool,
    pub(crate) active_turn_steer: bool,
    pub(crate) prompt_images: bool,
    pub(crate) dynamic_config: bool,
    pub(crate) coalesce_streaming_deltas: bool,
    pub(crate) collaboration_event_projection: bool,
}

impl StandardAcpCapabilityCeiling {
    pub(crate) const FULL: Self = Self {
        resume_session: true,
        load_session: true,
        native_session_import: true,
        native_session_compact: true,
        goal_set: true,
        active_turn_steer: false,
        prompt_images: true,
        dynamic_config: true,
        coalesce_streaming_deltas: true,
        collaboration_event_projection: true,
    };

    /// Full ACP capabilities except unverified mid-turn steering (for arbitrary
    /// user-configured Custom ACP servers).
    pub(crate) const CUSTOM: Self = Self {
        active_turn_steer: false,
        ..Self::FULL
    };

    pub(crate) const CORE_ONLY: Self = Self {
        resume_session: false,
        load_session: false,
        native_session_import: false,
        native_session_compact: false,
        goal_set: false,
        active_turn_steer: false,
        prompt_images: false,
        dynamic_config: false,
        coalesce_streaming_deltas: false,
        collaboration_event_projection: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NpmPackageManifestRequirement {
    pub(crate) package_dir: &'static str,
    pub(crate) name: &'static str,
    pub(crate) bin_name: &'static str,
    pub(crate) bin_path: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StandardAcpProfile {
    pub(crate) harness_id: &'static str,
    pub(crate) binding_id: &'static str,
    pub(crate) launch: StandardAcpLaunch,
    pub(crate) fixed_args: &'static [&'static str],
    pub(crate) version_probe_args: &'static [&'static str],
    pub(crate) version_shape: StandardAcpVersionShape,
    pub(crate) client_capabilities: StandardAcpClientCapabilities,
    pub(crate) package_manifest: Option<NpmPackageManifestRequirement>,
    pub(crate) other_tool_label: &'static str,
    pub(crate) task_tool_lifecycle: bool,
    pub(crate) vendor_updates: &'static [(&'static str, UnmappedUpdate)],
    pub(crate) passthrough_env: &'static [&'static str],
    pub(crate) remediation: &'static str,
    pub(crate) agent_label: &'static str,
    pub(crate) refusal_label: &'static str,
    pub(crate) session_mode: Option<&'static str>,
    pub(crate) launch_policy: StandardAcpLaunchPolicy,
    pub(crate) elicitation: bool,
    /// Whether a `session/new` refused for sign-in leads Sage to call
    /// `authenticate` with a method that needs no input and to keep a notice
    /// naming the offered methods. Only user-defined agents: a curated
    /// agent fails with sign-in required and keeps its own guidance.
    pub(crate) authenticate_on_auth_required: bool,
    /// Characterisation proved `session/close` even where the agent does not
    /// advertise it; otherwise only an advertised close is used.
    pub(crate) close_characterised: bool,
    /// Extra CLI flag appended when `McpAdmission` includes any HTTP/SSE MCP server.
    pub(crate) http_mcp_arg: Option<&'static str>,
    /// Extra CLI flag appended when OS sandbox launch option is enabled.
    pub(crate) sandbox_arg: Option<&'static str>,
    /// Extra CLI flag repeated for each secondary project root.
    pub(crate) add_dir_arg: Option<&'static str>,
    /// Whether access enforcement delegates to the harness's advertised ACP session modes.
    pub(crate) mode_governed_access: bool,
    /// Curated session-capability ceiling enforced at registry and `initialize` negotiation.
    pub(crate) capability_ceiling: StandardAcpCapabilityCeiling,
}

const ANTIGRAVITY_PASSTHROUGH_ENV: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "AGY_ADC_AUTH",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_APPLICATION_CREDENTIALS",
];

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

const OPENCODE_VENDOR_UPDATES: &[(&str, UnmappedUpdate)] = &[];

pub(crate) const PROFILES: &[StandardAcpProfile] = &[
    StandardAcpProfile {
        harness_id: "claude-code",
        binding_id: "claude-agent-acp",
        launch: StandardAcpLaunch::NodeEntrypoint,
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
        mode_governed_access: false,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
    StandardAcpProfile {
        harness_id: "gemini-cli",
        binding_id: "gemini-cli-acp",
        launch: StandardAcpLaunch::NodeEntrypoint,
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
        mode_governed_access: false,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
    StandardAcpProfile {
        harness_id: "cursor-agent",
        binding_id: "cursor-agent-acp",
        launch: StandardAcpLaunch::NodeEntrypoint,
        fixed_args: &["acp"],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DateBuild,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        package_manifest: None,
        other_tool_label: "Cursor tool",
        task_tool_lifecycle: false,
        vendor_updates: CURSOR_VENDOR_UPDATES,
        passthrough_env: &[],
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
        mode_governed_access: false,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
    StandardAcpProfile {
        harness_id: "opencode",
        binding_id: "opencode-acp",
        launch: StandardAcpLaunch::DirectExecutable,
        fixed_args: &["acp"],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DottedNumeric,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: false,
            write_text_file: true,
        },
        package_manifest: Some(NpmPackageManifestRequirement {
            package_dir: "opencode-ai",
            name: "opencode-ai",
            bin_name: "opencode",
            bin_path: "./bin/opencode.exe",
        }),
        other_tool_label: "OpenCode tool",
        task_tool_lifecycle: false,
        vendor_updates: OPENCODE_VENDOR_UPDATES,
        passthrough_env: &[],
        remediation: "OpenCode ACP is unavailable in Sage until its live characterization is complete.",
        agent_label: "OpenCode",
        refusal_label: "OpenCode",
        session_mode: Some("build"),
        launch_policy: StandardAcpLaunchPolicy::OpenCodeAskConfig,
        elicitation: false,
        authenticate_on_auth_required: false,
        close_characterised: true,
        http_mcp_arg: None,
        sandbox_arg: None,
        add_dir_arg: None,
        mode_governed_access: false,
        capability_ceiling: StandardAcpCapabilityCeiling::CORE_ONLY,
    },
    StandardAcpProfile {
        harness_id: "antigravity",
        binding_id: "antigravity-acp",
        launch: StandardAcpLaunch::DirectExecutable,
        fixed_args: &["acp"],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DottedNumeric,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: true,
            write_text_file: false,
        },
        package_manifest: None,
        other_tool_label: "Tool",
        task_tool_lifecycle: true,
        vendor_updates: &[],
        passthrough_env: ANTIGRAVITY_PASSTHROUGH_ENV,
        remediation: "Run agy acp --login in a terminal, or configure GEMINI_API_KEY / Vertex AI ADC.",
        agent_label: "Antigravity",
        refusal_label: "Antigravity",
        session_mode: None,
        launch_policy: StandardAcpLaunchPolicy::Inherit,
        elicitation: true,
        authenticate_on_auth_required: true,
        close_characterised: true,
        http_mcp_arg: Some("--process-per-session"),
        sandbox_arg: Some("--sandbox"),
        add_dir_arg: Some("--add-dir"),
        mode_governed_access: true,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
];

pub(crate) fn profile_for(harness_id: &str) -> Option<&'static StandardAcpProfile> {
    PROFILES
        .iter()
        .find(|profile| profile.harness_id == harness_id)
}

impl StandardAcpVersionShape {
    pub(crate) fn accepts(self, value: &str) -> bool {
        match self {
            Self::DottedNumeric => dotted_numeric(value),
            Self::DateBuild => date_build(value),
            Self::Unprobed => value.is_empty(),
        }
    }
}

impl StandardAcpProfile {
    #[cfg(test)]
    pub(crate) fn auth_hint(self) -> Option<KnownHarnessSignIn> {
        known_harness_spec(self.harness_id).and_then(|spec| spec.sign_in)
    }
}

fn dotted_numeric(value: &str) -> bool {
    let mut parts = value.split('.');
    (0..3).all(|_| parts.next().is_some_and(numeric_component)) && parts.next().is_none()
}

fn date_build(value: &str) -> bool {
    let Some((date, build)) = value.split_once('-') else {
        return false;
    };
    let mut parts = date.split('.');
    let valid_date =
        (0..3).all(|_| parts.next().is_some_and(numeric_component)) && parts.next().is_none();
    valid_date
        && !build.is_empty()
        && build.len() <= 64
        && build.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn numeric_component(value: &str) -> bool {
    !value.is_empty() && value.len() <= 10 && value.bytes().all(|byte| byte.is_ascii_digit())
}

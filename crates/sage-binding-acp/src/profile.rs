use super::surface::UnmappedUpdate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardAcpVersionShape {
    DottedNumeric,
    Unprobed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardAcpLaunchPolicy {
    Inherit,
    OpenCodeAskConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandardAcpClientCapabilities {
    pub read_text_file: bool,
    pub write_text_file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandardAcpCapabilityCeiling {
    pub resume_session: bool,
    pub load_session: bool,
    pub native_session_import: bool,
    pub native_session_compact: bool,
    pub goal_set: bool,
    pub active_turn_steer: bool,
    pub prompt_images: bool,
    pub dynamic_config: bool,
    pub coalesce_streaming_deltas: bool,
    pub collaboration_event_projection: bool,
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
pub struct NpmPackageManifestRequirement {
    pub package_dir: &'static str,
    pub name: &'static str,
    pub bin_name: &'static str,
    pub bin_path: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandardAcpProfile {
    pub harness_id: &'static str,
    pub binding_id: &'static str,
    pub fixed_args: &'static [&'static str],
    pub version_probe_args: &'static [&'static str],
    pub version_shape: StandardAcpVersionShape,
    pub client_capabilities: StandardAcpClientCapabilities,
    pub package_manifest: Option<NpmPackageManifestRequirement>,
    pub other_tool_label: &'static str,
    pub task_tool_lifecycle: bool,
    pub vendor_updates: &'static [(&'static str, UnmappedUpdate)],
    pub passthrough_env: &'static [&'static str],
    pub launch_env: &'static [(&'static str, &'static str)],
    pub remediation: &'static str,
    pub agent_label: &'static str,
    pub refusal_label: &'static str,
    pub session_mode: Option<&'static str>,
    pub launch_policy: StandardAcpLaunchPolicy,
    pub elicitation: bool,
    pub authenticate_on_auth_required: bool,
    pub close_characterised: bool,
    pub http_mcp_arg: Option<&'static str>,
    pub sandbox_arg: Option<&'static str>,
    pub add_dir_arg: Option<&'static str>,
    pub full_access_arg: Option<&'static str>,
    pub always_allow_warning_key: Option<&'static str>,
    pub mode_governed_access: bool,
    pub own_files_dir: Option<&'static str>,
    pub accept_session_info_title: bool,
    pub capability_ceiling: StandardAcpCapabilityCeiling,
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

const OPENCODE_VENDOR_UPDATES: &[(&str, UnmappedUpdate)] = &[];

#[cfg_attr(
    not(any(test, feature = "test-support")),
    expect(unreachable_pub, reason = "re-exported for test support only")
)]
pub const PROFILES: &[StandardAcpProfile] = &[
    StandardAcpProfile {
        harness_id: "opencode",
        binding_id: "opencode-acp",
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
        launch_env: &[],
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
        full_access_arg: None,
        always_allow_warning_key: None,
        mode_governed_access: false,
        own_files_dir: None,
        accept_session_info_title: true,
        capability_ceiling: StandardAcpCapabilityCeiling {
            collaboration_event_projection: true,
            ..StandardAcpCapabilityCeiling::CORE_ONLY
        },
    },
    StandardAcpProfile {
        harness_id: "antigravity",
        binding_id: "antigravity-acp",
        fixed_args: &["acp"],
        version_probe_args: &["--version"],
        version_shape: StandardAcpVersionShape::DottedNumeric,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: false,
            write_text_file: false,
        },
        package_manifest: None,
        other_tool_label: "Tool",
        task_tool_lifecycle: true,
        vendor_updates: &[],
        passthrough_env: ANTIGRAVITY_PASSTHROUGH_ENV,
        launch_env: sage_acp_core::ANTIGRAVITY_LAUNCH_ENV,
        remediation: "Run agy login or agy acp --login in a terminal, or configure GEMINI_API_KEY / Vertex AI ADC.",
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
        full_access_arg: Some("--dangerously-skip-permissions"),
        always_allow_warning_key: Some("agy.security.warning"),
        mode_governed_access: true,
        own_files_dir: Some(".gemini/antigravity-cli/brain"),
        accept_session_info_title: false,
        capability_ceiling: StandardAcpCapabilityCeiling::FULL,
    },
];

pub fn profile_for(harness_id: &str) -> Option<&'static StandardAcpProfile> {
    PROFILES
        .iter()
        .find(|profile| profile.harness_id == harness_id)
}

impl StandardAcpVersionShape {
    pub fn accepts(self, value: &str) -> bool {
        match self {
            Self::DottedNumeric => dotted_numeric(value),
            Self::Unprobed => value.is_empty(),
        }
    }
}

fn dotted_numeric(value: &str) -> bool {
    let mut parts = value.split('.');
    (0..3).all(|_| parts.next().is_some_and(numeric_component)) && parts.next().is_none()
}

fn numeric_component(value: &str) -> bool {
    !value.is_empty() && value.len() <= 10 && value.bytes().all(|byte| byte.is_ascii_digit())
}

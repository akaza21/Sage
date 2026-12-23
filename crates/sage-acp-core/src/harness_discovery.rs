use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) mod binary_cache;
pub(crate) mod candidates;
pub(crate) mod claude;
pub(crate) mod display_versions;
#[cfg(unix)]
pub(crate) mod native_claude;
pub(crate) mod npm_package;
pub(crate) mod parsing;
pub(crate) mod pi;
pub(crate) mod unix_roots;
pub(crate) mod validation;
pub(crate) mod version_probe;
pub(crate) mod windows_claude;

pub use binary_cache::{
    BINARY_PROBE_FAILURE_BACKOFF_MS, BinaryFileIdentity, now_epoch_ms, read_binary_identity,
    write_json_atomic,
};
pub use candidates::{find_local_executable_in_path, look_for_installed_harnesses};
pub use claude::cached_sha256_file;
#[cfg(any(test, feature = "test-support"))]
pub use display_versions::enrich_installed_harness_versions;
pub use display_versions::{
    DisplayVersionCache, discover_installed_harness_presence_with_overrides,
    enrich_installed_harness_versions_each_with_sources,
};
#[cfg(any(test, feature = "test-support"))]
pub use npm_package::npm_package_bin;
#[cfg(any(windows, test, feature = "test-support"))]
pub use npm_package::npm_package_bin_from_manifest;
use parsing::parse_harness_display_version;
#[cfg(any(test, feature = "test-support"))]
pub use pi::discover_pi_launch;
pub use pi::{DiscoveredPiLaunch, PiLaunchDiscovery, discover_pi_launch_near};
use sage_domain::harness::HarnessBrand;
pub use unix_roots::{
    discover_nvm_node_bins, unix_known_install_roots, unix_node_candidate_roots,
    unix_npm_global_roots,
};
use validation::authentic_harness_file as validate_harness_file;
pub use validation::{clean_display_path, is_local_probe_root, validate_override_file};
use version_probe::run_version_command;
pub use windows_claude::discover_windows_claude_desktop_bundle;

pub const PATH_BYTES_MAX: usize = 32 * 1024;
pub const PI_PACKAGE: &str = "@earendil-works/pi-coding-agent";
pub(crate) const PI_LEGACY_PACKAGE: &str = "@mariozechner/pi-coding-agent";
pub(crate) const KNOWN_INSTALL_ROOT_CAP: usize = 24;
pub(crate) const VERSION_OUTPUT_BYTES_MAX: usize = 16 * 1024;
pub(crate) const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const VERSION_REAP_TIMEOUT: Duration = Duration::from_millis(250);
pub(crate) const VERSION_POLL_INTERVAL: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessExecutable {
    Antigravity,
    Codex,
    Claude,
    Pi,
    Gemini,
    OpenCode,
    CursorAgent,
    OhMyPi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallLayout {
    Antigravity,
    NpmGlobal,
    CursorAgent,
}

pub const ANTIGRAVITY_LAUNCH_ENV: &[(&str, &str)] = &[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")];
pub const CLAUDE_MIN_VERSION: &str = "2.1.300";
pub const ANTIGRAVITY_MIN_VERSION: &str = "1.5.1";

#[derive(Debug, Clone, Copy)]
pub struct KnownHarnessSpec {
    pub id: &'static str,
    pub binding_id: Option<&'static str>,
    pub executable: HarnessExecutable,
    pub install_layout: InstallLayout,
    pub sign_in: Option<KnownHarnessSignIn>,
    pub brand: Option<HarnessBrand>,
    pub install_command: Option<&'static str>,
    pub update_command: Option<&'static str>,
    pub minimum_version: Option<&'static str>,
    pub config_dir_env_var: Option<&'static str>,
    pub launch_env: &'static [(&'static str, &'static str)],
    pub usage_probe_on_demand_only: bool,
}

#[cfg(windows)]
const ANTIGRAVITY_INSTALL_COMMAND: &str = "irm https://antigravity.google/cli/install.ps1 | iex";
#[cfg(not(windows))]
const ANTIGRAVITY_INSTALL_COMMAND: &str =
    "curl -fsSL https://antigravity.google/cli/install.sh | bash";

#[cfg(windows)]
const CLAUDE_INSTALL_COMMAND: &str = "irm https://claude.ai/install.ps1 | iex";
#[cfg(not(windows))]
const CLAUDE_INSTALL_COMMAND: &str = "curl -fsSL https://claude.ai/install.sh | bash";

#[cfg(windows)]
const CURSOR_AGENT_INSTALL_COMMAND: Option<&str> = None;
#[cfg(not(windows))]
const CURSOR_AGENT_INSTALL_COMMAND: Option<&str> =
    Some("curl https://cursor.com/install -fsS | bash");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownHarnessSignIn {
    pub command: &'static str,
    pub hint: &'static str,
    pub status_check: Option<sage_domain::harness::HarnessSignInCheck>,
}

pub const KNOWN_HARNESS_SPECS: &[KnownHarnessSpec] = &[
    KnownHarnessSpec {
        id: "codex",
        binding_id: Some("codex-app-server"),
        executable: HarnessExecutable::Codex,
        install_layout: InstallLayout::NpmGlobal,
        sign_in: Some(KnownHarnessSignIn {
            command: "codex login",
            hint: "Sign in to your Codex account.",
            status_check: None,
        }),
        brand: Some(HarnessBrand::Codex),
        install_command: Some("npm install -g @openai/codex"),
        update_command: Some("npm install -g @openai/codex@latest"),
        minimum_version: Some(sage_acp_protocol::codex_compatibility::CODEX_MIN_VERSION),
        config_dir_env_var: Some("CODEX_HOME"),
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
    KnownHarnessSpec {
        id: "claude-code",
        binding_id: Some("claude-code-sdk"),
        executable: HarnessExecutable::Claude,
        install_layout: InstallLayout::NpmGlobal,
        sign_in: Some(KnownHarnessSignIn {
            command: "claude auth login",
            hint: "Complete sign-in in the terminal.",
            status_check: Some(sage_domain::harness::HarnessSignInCheck::ClaudeCli),
        }),
        brand: Some(HarnessBrand::Claude),
        install_command: Some(CLAUDE_INSTALL_COMMAND),
        update_command: Some("claude update"),
        minimum_version: Some(CLAUDE_MIN_VERSION),
        config_dir_env_var: Some("CLAUDE_CONFIG_DIR"),
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
    KnownHarnessSpec {
        id: "pi",
        binding_id: Some("pi-rpc"),
        executable: HarnessExecutable::Pi,
        install_layout: InstallLayout::NpmGlobal,
        sign_in: Some(KnownHarnessSignIn {
            command: "pi",
            hint: "Then run /login.",
            status_check: None,
        }),
        brand: Some(HarnessBrand::Pi),
        install_command: Some("npm install -g @earendil-works/pi-coding-agent"),
        update_command: Some("npm install -g @earendil-works/pi-coding-agent@latest"),
        minimum_version: Some(crate::BRIDGE_PI_VERSION),
        config_dir_env_var: None,
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
    KnownHarnessSpec {
        id: "gemini-cli",
        binding_id: None,
        executable: HarnessExecutable::Gemini,
        install_layout: InstallLayout::NpmGlobal,
        sign_in: Some(KnownHarnessSignIn {
            command: "gemini",
            hint: "Follow the sign-in prompts.",
            status_check: None,
        }),
        brand: None,
        install_command: Some("npm install -g @google/gemini-cli"),
        update_command: Some("npm install -g @google/gemini-cli@latest"),
        minimum_version: None,
        config_dir_env_var: None,
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
    KnownHarnessSpec {
        id: "opencode",
        binding_id: Some("opencode-acp"),
        executable: HarnessExecutable::OpenCode,
        install_layout: InstallLayout::NpmGlobal,
        sign_in: Some(KnownHarnessSignIn {
            command: "opencode auth login",
            hint: "Choose the provider to sign in.",
            status_check: None,
        }),
        brand: Some(HarnessBrand::OpenCode),
        install_command: Some("npm install -g opencode-ai"),
        update_command: Some("npm install -g opencode-ai@latest"),
        minimum_version: None,
        config_dir_env_var: None,
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
    KnownHarnessSpec {
        id: "cursor-agent",
        binding_id: None,
        executable: HarnessExecutable::CursorAgent,
        install_layout: InstallLayout::CursorAgent,
        sign_in: Some(KnownHarnessSignIn {
            command: "cursor-agent login",
            hint: "Sign in to Cursor Agent.",
            status_check: None,
        }),
        brand: None,
        install_command: CURSOR_AGENT_INSTALL_COMMAND,
        update_command: CURSOR_AGENT_INSTALL_COMMAND,
        minimum_version: None,
        config_dir_env_var: None,
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
    KnownHarnessSpec {
        id: "antigravity",
        binding_id: Some("antigravity-acp"),
        executable: HarnessExecutable::Antigravity,
        install_layout: InstallLayout::Antigravity,
        sign_in: Some(KnownHarnessSignIn {
            command: "agy login",
            hint: "Sign in to your Google Antigravity account, or configure GEMINI_API_KEY / Vertex ADC.",
            status_check: None,
        }),
        brand: Some(HarnessBrand::Antigravity),
        install_command: Some(ANTIGRAVITY_INSTALL_COMMAND),
        update_command: Some(ANTIGRAVITY_INSTALL_COMMAND),
        minimum_version: Some(ANTIGRAVITY_MIN_VERSION),
        config_dir_env_var: None,
        launch_env: ANTIGRAVITY_LAUNCH_ENV,
        usage_probe_on_demand_only: true,
    },
    KnownHarnessSpec {
        id: "oh-my-pi",
        binding_id: None,
        executable: HarnessExecutable::OhMyPi,
        install_layout: InstallLayout::NpmGlobal,
        sign_in: None,
        brand: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
        launch_env: &[],
        usage_probe_on_demand_only: false,
    },
];

pub fn known_harness_spec(id: &str) -> Option<&'static KnownHarnessSpec> {
    KNOWN_HARNESS_SPECS.iter().find(|spec| spec.id == id)
}

/// Unified minimum-version floor lookup across all curated harnesses (`H3`).
pub fn minimum_harness_version(id: &str) -> Option<&'static str> {
    known_harness_spec(id).and_then(|spec| spec.minimum_version)
}

/// Unified curated update command lookup across all curated harnesses (`H3`).
pub fn harness_update_command(id: &str) -> Option<&'static str> {
    known_harness_spec(id).and_then(|spec| spec.update_command)
}

pub fn known_harness_id_for_binding(binding_id: &str) -> Option<&'static str> {
    KNOWN_HARNESS_SPECS
        .iter()
        .find(|spec| spec.binding_id == Some(binding_id))
        .map(|spec| spec.id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HarnessVersion {
    major: u32,
    minor: u32,
    patch: u32,
}

impl std::fmt::Display for HarnessVersion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverySource {
    Override,
    Path,
    KnownInstallRoot,
}

impl From<DiscoverySource> for sage_domain::harness::HarnessBinarySource {
    fn from(source: DiscoverySource) -> Self {
        match source {
            DiscoverySource::Override => Self::Override,
            DiscoverySource::Path => Self::Path,
            DiscoverySource::KnownInstallRoot => Self::KnownInstallRoot,
        }
    }
}

#[derive(Clone, Copy)]
pub struct ProbeLimits {
    pub command_deadline: Duration,
    pub reap_deadline: Duration,
    pub output_bytes_max: usize,
}

impl ProbeLimits {
    pub const PRODUCTION: Self = Self {
        command_deadline: VERSION_TIMEOUT,
        reap_deadline: VERSION_REAP_TIMEOUT,
        output_bytes_max: VERSION_OUTPUT_BYTES_MAX,
    };
}

pub fn authentic_harness_file(path: &Path, expected_basename: &str) -> bool {
    validate_harness_file(path, expected_basename)
}

pub fn claude_sdk_executable(launcher: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    if let Some(target) = native_claude::target(launcher) {
        return Some(target);
    }
    validation::authentic_regular_file(launcher)
        .then(|| launcher.canonicalize().ok())
        .flatten()
}

pub fn authentic_regular_file(path: &Path) -> bool {
    validation::authentic_regular_file(path)
}

#[cfg(any(test, feature = "test-support"))]
pub fn sha256_file(path: &Path) -> Option<String> {
    claude::sha256_file(path)
}

pub fn authentic_npm_global_descendant(root: &Path, relative: impl AsRef<Path>) -> bool {
    validation::authentic_descendant_file(root, relative)
}

pub fn path_candidates_for_basename(expected_basename: &str) -> Vec<PathBuf> {
    candidates::path_candidates_for_basename(expected_basename)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledHarness {
    pub id: &'static str,
    pub executable: PathBuf,
    pub version: Option<String>,
}

pub(crate) fn probe_target_for_source(
    harness: HarnessExecutable,
    executable: &Path,
    is_override: bool,
) -> Option<Cow<'_, Path>> {
    #[cfg(unix)]
    if harness == HarnessExecutable::Claude
        && let Some(target) = native_claude::target(executable)
    {
        return Some(Cow::Owned(target));
    }
    let expected = is_override
        || validation::expected_basenames(harness)
            .iter()
            .any(|basename| executable.file_name() == Some(std::ffi::OsStr::new(basename)));
    (expected && validation::authentic_regular_file(executable))
        .then_some(Cow::Borrowed(executable))
}

pub fn revalidate_harness_version(id: &str, executable: &Path) -> Option<String> {
    let spec = known_harness_spec(id)?;
    let target = probe_target_for_source(spec.executable, executable, true)?;
    let output = run_version_command(&target, spec.launch_env, ProbeLimits::PRODUCTION)?;
    parse_harness_display_version(spec.executable, &output.stdout)
        .or_else(|| parse_harness_display_version(spec.executable, &output.stderr))
}

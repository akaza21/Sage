use std::{
    borrow::Cow,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use sage_core::win32_path::simplified;

pub(crate) mod binary_cache;
pub(crate) mod candidates;
pub(crate) mod claude;
pub(crate) mod display_versions;
#[cfg(unix)]
pub(crate) mod native_claude;
pub(crate) mod npm_package;
pub(crate) mod parsing;
pub(crate) mod pi;
mod search_path;
pub(crate) mod unix_roots;
pub(crate) mod validation;
pub(crate) mod version_probe;
pub(crate) mod windows_claude;

pub use binary_cache::{
    BINARY_PROBE_FAILURE_BACKOFF_MS, BinaryFileIdentity, now_epoch_ms, read_binary_identity,
    write_json_atomic,
};
pub use candidates::{
    find_local_executable_in_path, look_for_installed_harnesses, path_candidates_for_basename,
};
pub use claude::cached_sha256_file;
pub use claude::sha256_file;
pub use display_versions::{
    DisplayVersionCache, discover_installed_harness_presence_with_overrides,
    enrich_installed_harness_versions_each_with_sources, installed_programs,
};
pub use npm_package::shim_target;
use parsing::parse_harness_display_version;
pub use pi::{DiscoveredPiLaunch, PiLaunchDiscovery, discover_pi_launch_near};
use sage_domain::harness::HarnessBrand;
pub use search_path::{complete_search_path, search_path_with};
pub use unix_roots::{
    discover_nvm_node_bins, unix_known_install_roots, unix_node_candidate_roots,
    unix_npm_global_roots,
};
pub use validation::{
    authentic_harness_file, authentic_regular_file, clean_display_path, is_local_probe_root,
    validate_override_file,
};
use version_probe::run_version_command;
pub use windows_claude::discover_windows_claude_desktop_bundle;

pub const PATH_BYTES_MAX: usize = 32 * 1024;
pub const PI_PACKAGE: &str = "@earendil-works/pi-coding-agent";
pub(crate) const PI_LEGACY_PACKAGE: &str = "@mariozechner/pi-coding-agent";
pub(crate) const KNOWN_INSTALL_ROOT_CAP: usize = 24;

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

pub const ANTIGRAVITY_LAUNCH_ENV: &[(&str, &str)] = &[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")];
pub const ANTIGRAVITY_SIGN_IN_AS_FILE: (&str, &str) = ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
pub const ANTIGRAVITY_SIGN_IN_AS_FILE_MIN_VERSION: &str = "1.5.28";
pub const ANTIGRAVITY_SIGN_IN_WITHOUT_BROWSER: &str = "agy login --no-browser";
pub const CLAUDE_MIN_VERSION: &str = "2.1.300";
pub const ANTIGRAVITY_MIN_VERSION: &str = "1.5.1";

#[derive(Debug, Clone, Copy)]
pub struct KnownHarnessSpec {
    pub id: &'static str,
    pub binding_id: Option<&'static str>,
    pub executable: HarnessExecutable,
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
macro_rules! through_cmd {
    ($command:literal) => {
        concat!("cmd /c ", $command)
    };
}
#[cfg(not(windows))]
macro_rules! through_cmd {
    ($command:literal) => {
        $command
    };
}

pub fn npm_install_command(package: &str) -> String {
    format!("{}{package}", through_cmd!("npm install -g "))
}

pub fn terminal_command(executable: &Path, args: &[OsString]) -> String {
    let executable = quoted(&simplified(executable).to_string_lossy());
    let call = if cfg!(windows) && executable.starts_with('"') {
        "cmd /c call "
    } else {
        ""
    };
    let args = args.iter().map(|arg| quoted(&arg.to_string_lossy()));
    let parts: Vec<String> = std::iter::once(executable).chain(args).collect();
    format!("{call}{}", parts.join(" "))
}

fn quoted(raw: &str) -> String {
    let is_plain = |c: char| c.is_alphanumeric() || "-_./\\:=".contains(c);
    if !raw.chars().all(is_plain) && !raw.starts_with('"') {
        format!("\"{raw}\"")
    } else {
        raw.to_owned()
    }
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

impl KnownHarnessSpec {
    const fn new(id: &'static str, executable: HarnessExecutable) -> Self {
        Self {
            id,
            binding_id: None,
            executable,
            sign_in: None,
            brand: None,
            install_command: None,
            update_command: None,
            minimum_version: None,
            config_dir_env_var: None,
            launch_env: &[],
            usage_probe_on_demand_only: false,
        }
    }
}

const fn terminal_sign_in(command: &'static str, hint: &'static str) -> Option<KnownHarnessSignIn> {
    Some(KnownHarnessSignIn {
        command,
        hint,
        status_check: None,
    })
}

pub const KNOWN_HARNESS_SPECS: &[KnownHarnessSpec] = &[
    KnownHarnessSpec {
        binding_id: Some("codex-app-server"),
        sign_in: terminal_sign_in(
            through_cmd!("codex login"),
            "Sign in to your Codex account.",
        ),
        brand: Some(HarnessBrand::Codex),
        install_command: Some(through_cmd!("npm install -g @openai/codex")),
        update_command: Some(through_cmd!("npm install -g @openai/codex@latest")),
        minimum_version: Some(sage_acp_protocol::codex_compatibility::CODEX_MIN_VERSION),
        config_dir_env_var: Some("CODEX_HOME"),
        ..KnownHarnessSpec::new("codex", HarnessExecutable::Codex)
    },
    KnownHarnessSpec {
        binding_id: Some("claude-code-sdk"),
        sign_in: Some(KnownHarnessSignIn {
            command: through_cmd!("claude auth login"),
            hint: "Sign in to your Claude account.",
            status_check: Some(sage_domain::harness::HarnessSignInCheck::ClaudeCli),
        }),
        brand: Some(HarnessBrand::Claude),
        install_command: Some(CLAUDE_INSTALL_COMMAND),
        update_command: Some(through_cmd!("claude update")),
        minimum_version: Some(CLAUDE_MIN_VERSION),
        config_dir_env_var: Some("CLAUDE_CONFIG_DIR"),
        ..KnownHarnessSpec::new("claude-code", HarnessExecutable::Claude)
    },
    KnownHarnessSpec {
        binding_id: Some("pi-rpc"),
        sign_in: terminal_sign_in(through_cmd!("pi"), "Then run /login."),
        brand: Some(HarnessBrand::Pi),
        install_command: Some(through_cmd!(
            "npm install -g @earendil-works/pi-coding-agent"
        )),
        update_command: Some(through_cmd!(
            "npm install -g @earendil-works/pi-coding-agent@latest"
        )),
        minimum_version: Some(crate::BRIDGE_PI_VERSION),
        ..KnownHarnessSpec::new("pi", HarnessExecutable::Pi)
    },
    KnownHarnessSpec {
        sign_in: terminal_sign_in(through_cmd!("gemini"), "Follow the sign-in prompts."),
        install_command: Some(through_cmd!("npm install -g @google/gemini-cli")),
        update_command: Some(through_cmd!("npm install -g @google/gemini-cli@latest")),
        ..KnownHarnessSpec::new("gemini-cli", HarnessExecutable::Gemini)
    },
    KnownHarnessSpec {
        binding_id: Some("opencode-acp"),
        sign_in: terminal_sign_in(
            through_cmd!("opencode auth login"),
            "Choose the provider to sign in.",
        ),
        brand: Some(HarnessBrand::OpenCode),
        install_command: Some(through_cmd!("npm install -g opencode-ai")),
        update_command: Some(through_cmd!("npm install -g opencode-ai@latest")),
        ..KnownHarnessSpec::new("opencode", HarnessExecutable::OpenCode)
    },
    KnownHarnessSpec {
        sign_in: terminal_sign_in(
            through_cmd!("cursor-agent login"),
            "Sign in to Cursor Agent.",
        ),
        install_command: CURSOR_AGENT_INSTALL_COMMAND,
        update_command: CURSOR_AGENT_INSTALL_COMMAND,
        ..KnownHarnessSpec::new("cursor-agent", HarnessExecutable::CursorAgent)
    },
    KnownHarnessSpec {
        binding_id: Some("antigravity-acp"),
        sign_in: terminal_sign_in(
            "agy login",
            "Sign in to your Google Antigravity account, or configure GEMINI_API_KEY / Vertex ADC.",
        ),
        brand: Some(HarnessBrand::Antigravity),
        install_command: Some(ANTIGRAVITY_INSTALL_COMMAND),
        update_command: Some(ANTIGRAVITY_INSTALL_COMMAND),
        minimum_version: Some(ANTIGRAVITY_MIN_VERSION),
        launch_env: ANTIGRAVITY_LAUNCH_ENV,
        usage_probe_on_demand_only: true,
        ..KnownHarnessSpec::new("antigravity", HarnessExecutable::Antigravity)
    },
    KnownHarnessSpec {
        ..KnownHarnessSpec::new("oh-my-pi", HarnessExecutable::OhMyPi)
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
        command_deadline: Duration::from_secs(10),
        reap_deadline: Duration::from_millis(250),
        output_bytes_max: 16 * 1024,
    };
}

pub fn claude_sdk_executable(launcher: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    if let Some(target) = native_claude::target(launcher) {
        return Some(target);
    }
    let native = !cfg!(windows)
        || launcher
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    (native && authentic_regular_file(launcher))
        .then(|| launcher.canonicalize().ok())
        .flatten()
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
    (expected && authentic_regular_file(executable)).then_some(Cow::Borrowed(executable))
}

pub fn revalidate_harness_version(id: &str, executable: &Path) -> Option<String> {
    let spec = known_harness_spec(id)?;
    let target = probe_target_for_source(spec.executable, executable, true)?;
    probe_version(spec, &target)
}

pub(crate) fn probe_version(spec: &KnownHarnessSpec, target: &Path) -> Option<String> {
    let output = run_version_command(target, spec.launch_env, ProbeLimits::PRODUCTION)?;
    parse_harness_display_version(spec.executable, &output.stdout)
        .or_else(|| parse_harness_display_version(spec.executable, &output.stderr))
}

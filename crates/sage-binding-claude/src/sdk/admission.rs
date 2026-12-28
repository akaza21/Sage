use sage_core::sync::lock;
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};

use sage_acp_core::InstalledHarness;
use sage_acp_core::{
    AdapterRuntimeError, Admission, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs,
    LaunchSpec, ReleaseVersion, contained_launch_spec, digest_from_hex, digest_identity, hex,
    inherited_environment, runs_as_root, set_variable,
};
use sage_domain::harness::{HarnessCharacterisation, HarnessUnavailableReason};

use super::launch::SessionLaunch;

pub const CLAUDE_SDK_BINDING_ID: &str = "claude-code-sdk";
#[cfg(any(test, feature = "test-support"))]
pub(crate) const CLAUDE_CODE_VERSION: &str = "2.1.319";
const BINDING_DIGEST_DOMAIN: &[u8] = b"sage:claude-code-sdk:v1:";

const SDK_ARGS: [&str; 12] = [
    "--output-format",
    "stream-json",
    "--input-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompt-tool",
    "stdio",
    "--permission-mode",
    "default",
    "--setting-sources",
    "user,project,local",
];
const FULL_ACCESS_ARG: &str = "--allow-dangerously-skip-permissions";
#[cfg(unix)]
const NPM_PROGRAM: &str = "@anthropic-ai/claude-code/bin/claude.exe";

pub(super) fn sdk_args(full_access: bool) -> impl Iterator<Item = &'static str> {
    SDK_ARGS
        .into_iter()
        .chain(full_access.then_some(FULL_ACCESS_ARG))
}

/// Claude Code exits at once when root passes `FULL_ACCESS_ARG` outside a sandbox it knows.
pub(super) fn allows_full_access(root: bool, environment: &[(OsString, OsString)]) -> bool {
    !root
        || environment.iter().any(|(name, value)| {
            (name == "IS_SANDBOX" || name == "CLAUDE_CODE_BUBBLEWRAP") && value == "1"
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ClaudeSdkAdmissionUnavailable {
    #[error("Claude Code discovery is still in progress")]
    DiscoveryPending,
    #[error("Claude Code is not installed")]
    Absent,
    #[error("the installed Claude Code version could not be read")]
    VersionUnreadable,
    #[error("the installed Claude Code version is older than Sage supports")]
    VersionUnsupported,
    #[error("the Claude Code executable could not be read")]
    Unreadable,
    #[error("the Claude Code executable changed after admission")]
    Drift,
}

impl From<ClaudeSdkAdmissionUnavailable> for HarnessUnavailableReason {
    fn from(reason: ClaudeSdkAdmissionUnavailable) -> Self {
        use ClaudeSdkAdmissionUnavailable as Sdk;
        match reason {
            Sdk::DiscoveryPending => Self::AdmissionIncomplete,
            Sdk::Absent | Sdk::Unreadable | Sdk::VersionUnreadable => Self::CandidateInvalid,
            Sdk::VersionUnsupported => Self::VersionTooOld,
            Sdk::Drift => Self::DriftDetected,
        }
    }
}

#[derive(Debug)]
pub struct AdmittedClaudeSdkBinding {
    launcher: PathBuf,
    executable: PathBuf,
    version: String,
    sha256: [u8; 32],
    sha256_hex: String,
    byte_len: u64,
    binding_digest: [u8; 32],
    binding_digest_hex: String,
    config_dir: Option<String>,
}

fn version_characterisation(version: &str) -> HarnessCharacterisation {
    let (Some(found), Some(minimum)) = (
        ReleaseVersion::parse(version),
        ReleaseVersion::parse(sage_acp_core::CLAUDE_MIN_VERSION),
    ) else {
        return HarnessCharacterisation::Uncharacterised;
    };
    if found < minimum {
        HarnessCharacterisation::Uncharacterised
    } else if found.same_minor_line(&minimum) && !found.is_prerelease() {
        HarnessCharacterisation::Characterised
    } else {
        HarnessCharacterisation::NewerThanTested
    }
}

impl AdmittedClaudeSdkBinding {
    fn admit(
        installed: &InstalledHarness,
        config_dir: Option<String>,
    ) -> Result<Self, ClaudeSdkAdmissionUnavailable> {
        let version = installed
            .version
            .clone()
            .filter(|version| ReleaseVersion::parse(version).is_some())
            .ok_or(ClaudeSdkAdmissionUnavailable::VersionUnreadable)?;
        if !version_characterisation(&version).runs_tested_features() {
            return Err(ClaudeSdkAdmissionUnavailable::VersionUnsupported);
        }
        let executable = sage_acp_core::claude_sdk_executable(&installed.executable)
            .ok_or(ClaudeSdkAdmissionUnavailable::Unreadable)?;
        #[cfg(unix)]
        if executable.file_name() != installed.executable.file_name()
            && executable.file_name().and_then(std::ffi::OsStr::to_str) != Some(version.as_str())
            && !executable.ends_with(NPM_PROGRAM)
        {
            return Err(ClaudeSdkAdmissionUnavailable::Drift);
        }
        let sha256_hex = sage_acp_core::cached_sha256_file(&executable)
            .ok_or(ClaudeSdkAdmissionUnavailable::Unreadable)?;
        let sha256 =
            digest_from_hex(&sha256_hex).ok_or(ClaudeSdkAdmissionUnavailable::Unreadable)?;
        let byte_len = std::fs::metadata(&executable)
            .map_err(|_| ClaudeSdkAdmissionUnavailable::Unreadable)?
            .len();
        let mut digest = Sha256::new();
        digest.update(BINDING_DIGEST_DOMAIN);
        digest.update(version.as_bytes());
        digest.update(sha256);
        if let Some(dir) = config_dir.as_deref() {
            digest.update(b":cfg:");
            digest.update(dir.as_bytes());
        }
        let binding_digest: [u8; 32] = digest.finalize().into();
        Ok(Self {
            launcher: installed.executable.clone(),
            executable,
            version,
            sha256,
            sha256_hex,
            byte_len,
            binding_digest_hex: hex(&binding_digest),
            binding_digest,
            config_dir,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn for_test() -> Self {
        Self {
            launcher: PathBuf::from("/fixture/claude"),
            executable: PathBuf::from("/fixture/claude"),
            version: CLAUDE_CODE_VERSION.into(),
            sha256: [1; 32],
            sha256_hex: hex(&[1; 32]),
            byte_len: 1,
            binding_digest: [7; 32],
            binding_digest_hex: hex(&[7; 32]),
            config_dir: None,
        }
    }

    pub fn binding_digest(&self) -> [u8; 32] {
        self.binding_digest
    }
    pub fn binding_digest_hex(&self) -> &str {
        &self.binding_digest_hex
    }
    pub fn artifact_digest(&self) -> &str {
        &self.sha256_hex
    }
    pub(super) fn probe_executable(&self) -> &std::path::Path {
        &self.executable
    }
    pub fn harness_version(&self) -> &str {
        &self.version
    }
    pub fn characterisation(&self) -> HarnessCharacterisation {
        version_characterisation(&self.version)
    }

    pub fn revalidate(&self) -> Result<(), ClaudeSdkAdmissionUnavailable> {
        let current = self.launcher == self.executable
            || std::fs::canonicalize(&self.launcher).is_ok_and(|path| path == self.executable);
        (current
            && sage_acp_core::cached_sha256_file(&self.executable).as_deref()
                == Some(self.sha256_hex.as_str()))
        .then_some(())
        .ok_or(ClaudeSdkAdmissionUnavailable::Drift)
    }

    pub(crate) fn launch_spec(
        &self,
        epoch: u64,
        root: sage_project::ProjectRootAuthority,
        session: &SessionLaunch,
        mcp: &sage_acp_core::McpAdmission,
    ) -> Result<LaunchSpec, AdapterRuntimeError> {
        fn unavailable<E>(_: E) -> AdapterRuntimeError {
            AdapterRuntimeError::LaunchUnavailable
        }
        self.revalidate().map_err(unavailable)?;
        root.revalidate().map_err(unavailable)?;
        let identity = digest_identity(self.binding_digest);
        let artifact = ArtifactExpectation::new(
            identity,
            self.executable.clone(),
            self.sha256,
            self.byte_len,
        );
        let mut environment = self.session_launch_environment();
        let config = super::fork::config_directory(&environment);
        let mut args: Vec<OsString> = sdk_args(allows_full_access(runs_as_root(), &environment))
            .map(OsString::from)
            .collect();
        args.extend(session.args(config.as_deref())?);
        if let Some(mcp_json) = mcp.claude_config().map_err(unavailable)? {
            args.extend(["--mcp-config".into(), OsString::from(mcp_json)]);
            if let Some(allowed) = mcp.claude_artifact_allowed_tools() {
                args.extend(["--allowedTools".into(), OsString::from(allowed)]);
            }
            for (key, value) in mcp.stdio_environment().map_err(unavailable)? {
                set_variable(&mut environment, &key, value);
            }
        }
        Ok(contained_launch_spec(
            identity,
            epoch,
            artifact.map_err(unavailable)?,
            BoundedOsArgs::new(args).map_err(unavailable)?,
            BoundedEnvironment::new(environment).map_err(unavailable)?,
            root,
        ))
    }
}

impl AdmittedClaudeSdkBinding {
    pub fn effective_launch_environment(&self) -> Vec<(OsString, OsString)> {
        let mut env = inherited_environment();
        if let Some(dir) = self.config_dir.as_deref().filter(|s| !s.is_empty()) {
            set_variable(&mut env, "CLAUDE_CONFIG_DIR", dir);
        }
        env
    }

    fn session_launch_environment(&self) -> Vec<(OsString, OsString)> {
        let mut env = self.effective_launch_environment();
        env.retain(|(name, _)| !name.eq_ignore_ascii_case(EFFORT_OVERRIDE));
        for (key, value) in SESSION_ENVIRONMENT {
            set_variable(&mut env, key, value);
        }
        env
    }

    pub fn config_directory(&self) -> Option<PathBuf> {
        super::fork::config_directory(&self.effective_launch_environment())
    }
}

/// Claude would follow it instead of the effort picked in the chat.
const EFFORT_OVERRIDE: &str = "CLAUDE_CODE_EFFORT_LEVEL";

const SESSION_ENVIRONMENT: [(&str, &str); 4] = [
    ("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "true"),
    ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
    ("CLAUDE_CODE_FORWARD_SUBAGENT_TEXT", "1"),
    ("ENABLE_TOOL_SEARCH", "false"),
];

#[derive(Debug)]
pub struct ClaudeSdkBindingRegistration {
    state: Admission<AdmittedClaudeSdkBinding, ClaudeSdkAdmissionUnavailable>,
    config_dir: Mutex<Option<String>>,
}

impl ClaudeSdkBindingRegistration {
    pub fn startup() -> Self {
        Self {
            state: Admission::new(
                Err(ClaudeSdkAdmissionUnavailable::DiscoveryPending),
                ClaudeSdkAdmissionUnavailable::Drift,
            ),
            config_dir: Mutex::new(None),
        }
    }

    pub fn set_config_dir(&self, dir: Option<String>) {
        *lock(&self.config_dir) = dir;
    }

    fn admit(
        &self,
        installed: &InstalledHarness,
    ) -> Result<Arc<AdmittedClaudeSdkBinding>, ClaudeSdkAdmissionUnavailable> {
        let config_dir = lock(&self.config_dir).clone();
        AdmittedClaudeSdkBinding::admit(installed, config_dir).map(Arc::new)
    }

    pub fn apply_discovery(&self, installed: Option<&InstalledHarness>) {
        self.state.set(
            installed
                .ok_or(ClaudeSdkAdmissionUnavailable::Absent)
                .and_then(|installed| self.admit(installed)),
        );
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedClaudeSdkBinding>, ClaudeSdkAdmissionUnavailable> {
        let binding = self.state.current()?;
        if binding.revalidate().is_ok() {
            return Ok(binding);
        }
        let readmitted = self.admit(&InstalledHarness {
            id: "claude-code",
            executable: binding.launcher.clone(),
            version: sage_acp_core::revalidate_harness_version("claude-code", &binding.launcher),
        })?;
        self.state.replace(&binding, Ok(readmitted))
    }

    pub fn is_available(&self) -> bool {
        self.state.is_available()
    }

    pub fn discovery_pending(&self) -> bool {
        self.unavailable() == Some(ClaudeSdkAdmissionUnavailable::DiscoveryPending)
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedClaudeSdkBinding>> {
        self.state.current().ok()
    }

    pub fn refused_below(&self) -> Option<&'static str> {
        (self.unavailable() == Some(ClaudeSdkAdmissionUnavailable::VersionUnsupported))
            .then_some(sage_acp_core::CLAUDE_MIN_VERSION)
    }

    pub fn unavailable(&self) -> Option<ClaudeSdkAdmissionUnavailable> {
        self.state.unavailable()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_release_from_the_supported_minimum_runs_and_only_the_2_1_line_is_tested() {
        use HarnessCharacterisation::{Characterised, NewerThanTested, Uncharacterised};
        for (version, expected) in [
            ("2.1.300", Characterised),
            ("2.1.1000", Characterised),
            ("2.1.320-beta.1", NewerThanTested),
            ("2.2.0", NewerThanTested),
            ("3.0.0", NewerThanTested),
            ("2.1.299", Uncharacterised),
            ("2.1.300-rc.1", Uncharacterised),
            ("2.1", Uncharacterised),
        ] {
            let found = version_characterisation(version);
            assert_eq!(found, expected, "{version}");
            let runs = expected != Uncharacterised;
            assert_eq!(found.runs_tested_features(), runs, "{version}");
        }
    }

    #[test]
    fn root_gets_no_full_access_outside_a_sandbox() {
        let set = |name: &str, value: &str| vec![(name.into(), value.into())];
        for (root, environment, offered) in [
            (false, vec![], true),
            (true, vec![], false),
            (true, set("IS_SANDBOX", "1"), true),
            (true, set("IS_SANDBOX", "0"), false),
            (true, set("CLAUDE_CODE_BUBBLEWRAP", "1"), true),
        ] {
            let full_access = allows_full_access(root, &environment);
            assert_eq!(full_access, offered, "{root} {environment:?}");
            assert_eq!(
                sdk_args(full_access).any(|arg| arg == FULL_ACCESS_ARG),
                offered
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_npm_program_is_admitted_and_a_foreign_target_is_not() {
        for (target, unavailable) in [
            (
                "lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
                None,
            ),
            (
                "lib/node_modules/@anthropic-ai/claude-code/bin/other",
                Some(ClaudeSdkAdmissionUnavailable::Drift),
            ),
            (
                "lib/node_modules/other/bin/claude.exe",
                Some(ClaudeSdkAdmissionUnavailable::Drift),
            ),
        ] {
            let home = sage_test_support::temp_dir::TestTempDir::new("claude-npm");
            let program = home.path().join(target);
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(&program, "program").unwrap();
            let launcher = home.path().join("claude");
            std::os::unix::fs::symlink(&program, &launcher).unwrap();
            let registration = ClaudeSdkBindingRegistration::startup();
            registration.apply_discovery(Some(&InstalledHarness {
                id: "claude-code",
                executable: launcher,
                version: Some(CLAUDE_CODE_VERSION.into()),
            }));
            assert_eq!(registration.unavailable(), unavailable, "{target}");
        }
    }

    #[test]
    fn a_missing_or_unsupported_cli_is_reported_not_admitted() {
        use ClaudeSdkAdmissionUnavailable::{
            Absent, DiscoveryPending, VersionUnreadable, VersionUnsupported,
        };
        let registration = ClaudeSdkBindingRegistration::startup();
        assert_eq!(registration.unavailable(), Some(DiscoveryPending));
        registration.apply_discovery(None);
        assert_eq!(registration.unavailable(), Some(Absent));
        for (version, unavailable, shown) in [
            (
                "2.0.1",
                VersionUnsupported,
                HarnessUnavailableReason::VersionTooOld,
            ),
            (
                "2.1",
                VersionUnreadable,
                HarnessUnavailableReason::CandidateInvalid,
            ),
        ] {
            registration.apply_discovery(Some(&InstalledHarness {
                id: "claude-code",
                executable: PathBuf::from("/nonexistent/claude"),
                version: Some(version.into()),
            }));
            assert_eq!(registration.unavailable(), Some(unavailable), "{version}");
            assert_eq!(HarnessUnavailableReason::from(unavailable), shown);
        }
    }
}

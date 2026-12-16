use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};

use sage_acp_core::InstalledHarness;
use sage_acp_core::{
    AdapterRuntimeError, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec,
    ReleaseVersion, contained_launch_spec, digest_identity, hex, present_environment,
};
use sage_domain::harness::{HarnessCharacterisation, HarnessUnavailableReason};

use super::launch::SessionLaunch;

pub const CLAUDE_SDK_BINDING_ID: &str = "claude-code-sdk";
#[cfg(any(
    test,
    feature = "test-support",
    all(windows, feature = "fixture", debug_assertions)
))]
pub(crate) const CLAUDE_CODE_VERSION: &str = "2.1.319";
const SUPPORTED_MINIMUM: &str = "2.1.300";
const BINDING_DIGEST_DOMAIN: &[u8] = b"sage:claude-code-sdk:v1:";

pub(super) const SDK_ARGS: [&str; 13] = [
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
    "--allow-dangerously-skip-permissions",
    "--setting-sources",
    "user,project,local",
];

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

#[cfg(all(windows, feature = "fixture", debug_assertions))]
#[path = "fixture_admission.rs"]
mod fixture;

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
    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    fixture: Option<sage_acp_core::FixtureSelection>,
}

fn version_characterisation(version: &str) -> HarnessCharacterisation {
    let (Some(found), Some(minimum)) = (
        ReleaseVersion::parse(version),
        ReleaseVersion::parse(SUPPORTED_MINIMUM),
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
        {
            return Err(ClaudeSdkAdmissionUnavailable::Drift);
        }
        let sha256_hex = sage_acp_core::cached_sha256_file(&executable)
            .ok_or(ClaudeSdkAdmissionUnavailable::Unreadable)?;
        let mut sha256 = [0_u8; 32];
        for (byte, pair) in sha256.iter_mut().zip(sha256_hex.as_bytes().chunks(2)) {
            *byte = std::str::from_utf8(pair)
                .ok()
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or(ClaudeSdkAdmissionUnavailable::Unreadable)?;
        }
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
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            fixture: None,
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
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            fixture: None,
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
    pub(super) fn probe_executable(&self) -> Option<&std::path::Path> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if self.fixture.is_some() {
            return None;
        }
        Some(&self.executable)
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
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if let Some(selection) = &self.fixture {
            let session = session.session_args(Some(&selection.durable_dir))?;
            return self.fixture_launch(selection, epoch, root, session);
        }
        root.revalidate().map_err(unavailable)?;
        let identity = digest_identity(self.binding_digest);
        let artifact = ArtifactExpectation::new(
            identity,
            self.executable.clone(),
            self.sha256,
            self.byte_len,
        );
        let mut environment = self.effective_launch_environment();
        let config = super::fork::config_directory(&environment);
        environment.extend(SESSION_ENVIRONMENT.map(|(key, value)| (key.into(), value.into())));
        let mut args = session.args(config.as_deref())?;
        if let Some(mcp_json) = mcp.claude_config().map_err(unavailable)? {
            args.extend(["--mcp-config".into(), OsString::from(mcp_json)]);
            if let Some(allowed) = mcp.claude_artifact_allowed_tools() {
                args.extend(["--allowedTools".into(), OsString::from(allowed)]);
            }
            for (key, value) in mcp.stdio_environment().map_err(unavailable)? {
                environment.push((key.into(), value.into()));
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
        let mut env = launch_environment();
        if let Some(dir) = self.config_dir.as_deref().filter(|s| !s.is_empty()) {
            env.retain(|(key, _)| key != "CLAUDE_CONFIG_DIR");
            env.push((OsString::from("CLAUDE_CONFIG_DIR"), OsString::from(dir)));
        }
        env
    }

    pub fn config_directory(&self) -> Option<PathBuf> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if let Some(selection) = &self.fixture {
            return Some(selection.durable_dir.clone());
        }
        super::fork::config_directory(&self.effective_launch_environment())
    }
}

const SESSION_ENVIRONMENT: [(&str, &str); 4] = [
    ("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "true"),
    ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
    ("CLAUDE_CODE_FORWARD_SUBAGENT_TEXT", "1"),
    ("ENABLE_TOOL_SEARCH", "false"),
];

pub fn launch_environment() -> Vec<(OsString, OsString)> {
    environment_from(|key| std::env::var_os(key))
}

fn environment_from(read: impl Fn(&str) -> Option<OsString>) -> Vec<(OsString, OsString)> {
    present_environment(&crate::LAUNCH_ENVIRONMENT_KEYS, read)
}

#[derive(Debug)]
enum RegistrationState {
    Pending,
    Unavailable(ClaudeSdkAdmissionUnavailable),
    Admitted(Arc<AdmittedClaudeSdkBinding>),
}

#[derive(Debug)]
pub struct ClaudeSdkBindingRegistration {
    state: Mutex<RegistrationState>,
    config_dir: Mutex<Option<String>>,
    fixture_only: bool,
}

impl ClaudeSdkBindingRegistration {
    pub fn startup() -> Self {
        Self {
            state: Mutex::new(RegistrationState::Pending),
            config_dir: Mutex::new(None),
            fixture_only: false,
        }
    }

    pub fn set_config_dir(&self, dir: Option<String>) {
        *self
            .config_dir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = dir;
    }

    fn current_config_dir(&self) -> Option<String> {
        self.config_dir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn apply_discovery(&self, installed: Option<&InstalledHarness>) {
        if self.fixture_only {
            return;
        }
        let cfg = self.current_config_dir();
        *self.lock_state() = match installed.map(|h| AdmittedClaudeSdkBinding::admit(h, cfg)) {
            None => RegistrationState::Unavailable(ClaudeSdkAdmissionUnavailable::Absent),
            Some(Ok(binding)) => RegistrationState::Admitted(Arc::new(binding)),
            Some(Err(reason)) => RegistrationState::Unavailable(reason),
        };
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedClaudeSdkBinding>, ClaudeSdkAdmissionUnavailable> {
        let binding = match &*self.lock_state() {
            RegistrationState::Admitted(binding) => Arc::clone(binding),
            RegistrationState::Pending => {
                return Err(ClaudeSdkAdmissionUnavailable::DiscoveryPending);
            }
            RegistrationState::Unavailable(reason) => return Err(*reason),
        };
        let Err(drift) = binding.revalidate() else {
            return Ok(binding);
        };
        if self.fixture_only {
            return Err(drift);
        }
        let version = sage_acp_core::revalidate_harness_version("claude-code", &binding.launcher);
        let readmitted = AdmittedClaudeSdkBinding::admit(
            &InstalledHarness {
                id: "claude-code",
                executable: binding.launcher.clone(),
                version,
            },
            self.current_config_dir(),
        )
        .map(Arc::new)?;
        let mut state = self.lock_state();
        match &*state {
            RegistrationState::Admitted(current) if Arc::ptr_eq(current, &binding) => {
                *state = RegistrationState::Admitted(Arc::clone(&readmitted));
                Ok(readmitted)
            }
            RegistrationState::Admitted(current) => Ok(Arc::clone(current)),
            RegistrationState::Pending => Err(ClaudeSdkAdmissionUnavailable::DiscoveryPending),
            RegistrationState::Unavailable(reason) => Err(*reason),
        }
    }

    pub fn is_available(&self) -> bool {
        matches!(*self.lock_state(), RegistrationState::Admitted(_))
    }

    pub fn discovery_pending(&self) -> bool {
        matches!(*self.lock_state(), RegistrationState::Pending)
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedClaudeSdkBinding>> {
        match &*self.lock_state() {
            RegistrationState::Admitted(binding) => Some(Arc::clone(binding)),
            _ => None,
        }
    }

    pub fn refused_below(&self) -> Option<&'static str> {
        (self.unavailable() == Some(ClaudeSdkAdmissionUnavailable::VersionUnsupported))
            .then_some(SUPPORTED_MINIMUM)
    }

    pub fn unavailable(&self) -> Option<ClaudeSdkAdmissionUnavailable> {
        match *self.lock_state() {
            RegistrationState::Pending => Some(ClaudeSdkAdmissionUnavailable::DiscoveryPending),
            RegistrationState::Unavailable(reason) => Some(reason),
            RegistrationState::Admitted(_) => None,
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, RegistrationState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_config_directory_stays_unset_in_the_child_environment() {
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let read = |config: Option<&str>| {
            environment_from(move |key| match key {
                "CLAUDE_CONFIG_DIR" => config.map(OsString::from),
                key if key == home => Some(OsString::from("/home/sage")),
                _ => None,
            })
        };
        assert_eq!(read(None), vec![(home.into(), "/home/sage".into())]);
        assert_eq!(read(Some("")), vec![(home.into(), "/home/sage".into())]);
        assert_eq!(
            read(Some("/elsewhere/.claude")),
            vec![
                ("CLAUDE_CONFIG_DIR".into(), "/elsewhere/.claude".into()),
                (home.into(), "/home/sage".into()),
            ]
        );
        // R8/Z2: session environment enables todo/task tools on newer Claude models (2.1.233+).
        assert!(
            SESSION_ENVIRONMENT
                .iter()
                .any(|&(k, v)| k == "CLAUDE_CODE_ENABLE_TODO_TOOLS" && v == "1"),
            "Z2: SESSION_ENVIRONMENT must set CLAUDE_CODE_ENABLE_TODO_TOOLS=1"
        );
    }

    #[test]
    fn admits_every_release_from_the_supported_minimum() {
        for (version, admitted) in [
            ("2.1.319", true),
            ("2.1.300", true),
            ("2.1.400", true),
            ("2.2.0", true),
            ("3.0.0", true),
            ("2.1.320-beta.1", true),
            ("2.1.299", false),
            ("2.1.300-rc.1", false),
            ("2.1", false),
        ] {
            assert_eq!(
                version_characterisation(version).runs_tested_features(),
                admitted,
                "{version}"
            );
        }
    }

    #[test]
    fn the_2_1_line_is_tested_and_later_lines_are_newer_than_tested() {
        use HarnessCharacterisation::{Characterised, NewerThanTested, Uncharacterised};
        for (version, expected) in [
            ("2.1.300", Characterised),
            ("2.1.319", Characterised),
            ("2.1.1000", Characterised),
            ("2.1.320-beta.1", NewerThanTested),
            ("2.2.0", NewerThanTested),
            ("3.0.0", NewerThanTested),
            ("2.1.299", Uncharacterised),
        ] {
            assert_eq!(version_characterisation(version), expected, "{version}");
        }
    }

    #[test]
    fn a_missing_or_unsupported_cli_is_reported_not_admitted() {
        let registration = ClaudeSdkBindingRegistration::startup();
        assert_eq!(
            registration.unavailable(),
            Some(ClaudeSdkAdmissionUnavailable::DiscoveryPending)
        );
        registration.apply_discovery(None);
        assert_eq!(
            registration.unavailable(),
            Some(ClaudeSdkAdmissionUnavailable::Absent)
        );
        registration.apply_discovery(Some(&InstalledHarness {
            id: "claude-code",
            executable: PathBuf::from("/nonexistent/claude"),
            version: Some("2.0.1".into()),
        }));
        assert_eq!(
            registration.unavailable(),
            Some(ClaudeSdkAdmissionUnavailable::VersionUnsupported)
        );
        assert_eq!(
            HarnessUnavailableReason::from(ClaudeSdkAdmissionUnavailable::VersionUnsupported),
            HarnessUnavailableReason::VersionTooOld
        );
        registration.apply_discovery(Some(&InstalledHarness {
            id: "claude-code",
            executable: PathBuf::from("/nonexistent/claude"),
            version: Some("2.1".into()),
        }));
        assert_eq!(
            registration.unavailable(),
            Some(ClaudeSdkAdmissionUnavailable::VersionUnreadable)
        );
        assert_eq!(
            HarnessUnavailableReason::from(ClaudeSdkAdmissionUnavailable::VersionUnreadable),
            HarnessUnavailableReason::CandidateInvalid
        );
    }
}

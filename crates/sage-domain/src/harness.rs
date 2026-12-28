use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub install_state: String,
    pub source: String,
    pub transport: HarnessTransport,
    pub binding_id: Option<String>,
    pub account_model_discovery: bool,
    #[serde(default)]
    pub access_modes: Vec<sage_acp_protocol::access_mode::AccessModeCapability>,
    pub version: Option<String>,
    pub version_checking: bool,
    pub bound_version: Option<String>,
    pub characterisation: Option<HarnessCharacterisation>,
    pub unavailable_reason: Option<HarnessUnavailableReason>,
    pub sign_in: Option<HarnessSignIn>,
    /// The brand mark of a curated harness; `None` for any other harness.
    #[serde(default)]
    pub brand: Option<HarnessBrand>,
    /// A newer published release of the installed CLI, from the last check.
    #[serde(default)]
    pub update: Option<HarnessUpdate>,
    /// The newest published release from the last check; `None` until one
    /// succeeds or while checking is off.
    #[serde(default)]
    pub latest_version: Option<String>,
    /// Whether the binding a new chat would use starts only in a Project
    /// with exactly one registered root, so a chat without a Project cannot
    /// start it.
    #[serde(default)]
    pub requires_project_root: bool,
    /// Resolved local executable path discovered or overridden for this harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<String>,
    /// Where the resolved executable was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_source: Option<HarnessBinarySource>,
    /// Curated one-liner command to install this harness when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_command: Option<String>,
    /// Curated one-liner command to update this harness when below floor or outdated (`H3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_command: Option<String>,
    /// Minimum release version Sage requires when the installed build is below floor (`H3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_version: Option<String>,
    /// Environment variable used when overriding this harness's config directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir_env_var: Option<String>,
}

/// Where Sage resolved a harness's executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessBinarySource {
    Override,
    Path,
    KnownInstallRoot,
}

/// A newer published release and the command that installs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessUpdate {
    pub latest_version: String,
    pub command: String,
    /// Curated known features that need a release newer than the installed
    /// one and no newer than the latest; at most `MAX_UPDATE_UNLOCKS`.
    #[serde(default)]
    pub unlocks: Vec<String>,
}

pub const MAX_UPDATE_UNLOCKS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessInstallState {
    Detecting,
    Available,
    Unavailable,
    NotInstalled,
}

impl HarnessInstallState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Detecting => "detecting",
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::NotInstalled => "notInstalled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessCharacterisation {
    /// The release Sage was tested with.
    Characterised,
    /// A later release. It keeps the tested features; the chat notes that it
    /// is newer than tested.
    NewerThanTested,
    /// An earlier release, or one whose version cannot be read.
    Uncharacterised,
}

impl HarnessCharacterisation {
    /// Whether the features Sage tested apply to this release.
    pub fn runs_tested_features(self) -> bool {
        matches!(self, Self::Characterised | Self::NewerThanTested)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessUnavailableReason {
    PlatformUnsupported,
    ObservationOnly,
    AdmissionIncomplete,
    DriftDetected,
    AdapterAbsent,
    AdapterVersionUnreadable,
    NodeAbsent,
    NodeVersionUnreadable,
    NodeEngineMismatch,
    /// The installed release predates the oldest one whose protocol Sage
    /// speaks; updating it fixes this.
    VersionTooOld,
    CandidateInvalid,
    SignInClosedToSsh,
    CapabilityProjectionUnavailable,
    NoNativeAcpEndpoint,
    AcpProbeUncharacterised,
    /// A Chat names a harness binding this build does not register; the
    /// entry keeps that Chat's display identity and is not a harness here.
    BindingMissing,
}

pub const SIGN_IN_CLOSED_TO_SSH: &str = "Windows does not open this agent's sign-in over SSH, and signing in again does not change that. Use another agent there. It may work if Sage is open on that computer and lets your other computers use it.";

/// Brand identity is curated install metadata, never inferred from a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessBrand {
    Antigravity,
    Claude,
    Codex,
    OpenCode,
    Pi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferedAuthKind {
    Agent,
    EnvVar,
    Terminal,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferedAuthMethod {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub kind: OfferedAuthKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_var: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessSignIn {
    pub command: String,
    pub hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_check: Option<HarnessSignInCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offered_methods: Option<Vec<OfferedAuthMethod>>,
}

/// A curated status/login adapter, never inferred from a display name or ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessSignInCheck {
    ClaudeCli,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HarnessTransport {
    Acp,
    LegacySimulator,
}

impl HarnessDefinition {
    pub fn validate_transport_contract(&self) -> Result<(), &'static str> {
        if self.account_model_discovery
            && (self.transport != HarnessTransport::Acp || self.binding_id.is_none())
        {
            return Err("account model discovery requires an ACP binding");
        }
        match (self.transport, self.binding_id.as_deref()) {
            (HarnessTransport::LegacySimulator, None) => Ok(()),
            (HarnessTransport::LegacySimulator, Some(_)) => {
                Err("legacy simulator cannot declare an ACP binding")
            }
            (HarnessTransport::Acp, None) if self.install_state != "available" => Ok(()),
            (HarnessTransport::Acp, None) => Err("an available ACP harness requires a binding ID"),
            (HarnessTransport::Acp, Some(binding_id))
                if !binding_id.is_empty()
                    && binding_id.len() <= 512
                    && !binding_id.contains('\0') =>
            {
                Ok(())
            }
            (HarnessTransport::Acp, Some(_)) => Err("ACP binding ID is invalid"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// The thinking levels this model takes, when the harness lists them
    /// before a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_levels: Option<Vec<String>>,
}

impl ModelOption {
    /// The id of the entry that leaves the choice to the agent; it is never sent to it.
    pub const AGENTS_OWN: &str = "Default";

    pub fn agents_own() -> Self {
        Self {
            id: Self::AGENTS_OWN.to_owned(),
            name: "Default model".to_owned(),
            description: None,
            is_default: Some(true),
            context_window: None,
            effort_levels: None,
        }
    }

    /// `model`, or the listed default when none is named.
    pub fn launched<'a>(models: &'a [Self], model: Option<&str>) -> Option<&'a Self> {
        models.iter().find(|entry| match model {
            Some(model) => entry.id == model,
            None => entry.is_default == Some(true),
        })
    }

    pub fn lists_effort(&self, effort: &str) -> bool {
        self.effort_levels
            .as_ref()
            .is_some_and(|levels| levels.iter().any(|level| level == effort))
    }
}

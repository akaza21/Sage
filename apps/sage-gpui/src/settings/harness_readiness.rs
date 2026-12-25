//! Harness readiness classification, filtering, and plain-language summaries
//! shared by `settings/harnesses.rs`, `settings/harness_card.rs`, and `settings/harness_drawer.rs`.

use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::harness::{HarnessCharacterisation, HarnessDefinition, HarnessUnavailableReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessAuthDisplay {
    SignedIn,
    NeedsSignIn,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessSummaryCounts {
    pub ready: usize,
    pub detecting: usize,
    pub needs_attention: usize,
    pub not_installed: usize,
}

impl HarnessSummaryCounts {
    pub fn format_summary(&self) -> String {
        let mut parts = Vec::new();
        if self.ready > 0 {
            parts.push(format!("{} ready locally", self.ready));
        }
        if self.detecting > 0 {
            parts.push(format!("{} checking", self.detecting));
        }
        if self.needs_attention > 0 {
            let verb = if self.needs_attention == 1 {
                "needs"
            } else {
                "need"
            };
            parts.push(format!("{} {verb} setup or sign-in", self.needs_attention));
        }
        if self.not_installed > 0 {
            parts.push(format!("{} not installed", self.not_installed));
        }
        if parts.is_empty() {
            "No local agents detected yet".to_owned()
        } else {
            parts.join(" · ")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessCardState {
    Ready,
    Detecting,
    NeedsSignIn,
    NeedsSetup,
    NotInstalled,
    NotSupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessReadinessGroup {
    Ready,
    NeedsAttention,
    NotInstalled,
    NotSupported,
}

pub fn classify_harness_readiness(harness: &HarnessDefinition) -> HarnessCardState {
    if harness.unavailable_reason == Some(HarnessUnavailableReason::ObservationOnly) {
        return HarnessCardState::NotSupported;
    }
    if harness.install_state == "detecting" || harness.version_checking {
        return HarnessCardState::Detecting;
    }
    match harness.install_state.as_str() {
        "available" => {
            let needs_auth = harness.sign_in.as_ref().is_some_and(|si| {
                si.offered_methods
                    .as_ref()
                    .is_some_and(|methods| !methods.is_empty())
            });
            if needs_auth {
                HarnessCardState::NeedsSignIn
            } else {
                HarnessCardState::Ready
            }
        }
        "unavailable" => HarnessCardState::NeedsSetup,
        _ => HarnessCardState::NotInstalled,
    }
}

/// Model-picker empty state. W57-P2-5: driven only by
/// [`classify_harness_readiness`], so the picker and the Settings badge agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelMenuEmptyState {
    Checking,
    NotInstalled,
    NeedsSignIn,
    DefaultModel,
}

impl ModelMenuEmptyState {
    pub fn classify(harness: Option<&HarnessDefinition>, models_loading: bool) -> Self {
        let install_state = harness.map_or("notInstalled", |h| h.install_state.as_str());
        if models_loading || install_state == "detecting" {
            Self::Checking
        } else if install_state == "notInstalled" {
            Self::NotInstalled
        } else if harness.map(classify_harness_readiness) == Some(HarnessCardState::NeedsSignIn) {
            Self::NeedsSignIn
        } else {
            Self::DefaultModel
        }
    }

    pub fn message(self, harness_name: &str) -> String {
        match self {
            Self::Checking => format!("Checking {harness_name}…"),
            Self::NotInstalled => format!("{harness_name} CLI is not installed on this machine."),
            Self::NeedsSignIn => format!("Sign in to {harness_name} to choose a model."),
            Self::DefaultModel => "Harness uses its default model.".to_owned(),
        }
    }
}

pub const fn readiness_group(state: HarnessCardState) -> HarnessReadinessGroup {
    match state {
        HarnessCardState::Ready | HarnessCardState::Detecting => HarnessReadinessGroup::Ready,
        HarnessCardState::NeedsSignIn | HarnessCardState::NeedsSetup => {
            HarnessReadinessGroup::NeedsAttention
        }
        HarnessCardState::NotInstalled => HarnessReadinessGroup::NotInstalled,
        HarnessCardState::NotSupported => HarnessReadinessGroup::NotSupported,
    }
}

pub fn is_harness_visible_in_settings(harness: &HarnessDefinition) -> bool {
    harness.unavailable_reason != Some(HarnessUnavailableReason::BindingMissing)
        && harness.source != "development"
}

pub fn harness_has_live_quota(
    harness: &HarnessDefinition,
    usage: Option<&ProviderUsageSummaryDto>,
) -> bool {
    usage.is_some_and(|u| {
        u.quotas.iter().any(|q| {
            q.harness_id == harness.id
                || harness.binding_id.as_deref() == Some(q.harness_id.as_str())
        })
    })
}

pub fn classify_harness_auth(
    harness: &HarnessDefinition,
    card_state: HarnessCardState,
    usage: Option<&ProviderUsageSummaryDto>,
) -> HarnessAuthDisplay {
    match card_state {
        HarnessCardState::NeedsSignIn => HarnessAuthDisplay::NeedsSignIn,
        HarnessCardState::Ready => {
            // N-005: only show "Signed in" when live quota/usage confirms authentication,
            // never merely because static `sign_in` CLI metadata exists.
            if harness_has_live_quota(harness, usage) {
                HarnessAuthDisplay::SignedIn
            } else {
                HarnessAuthDisplay::None
            }
        }
        HarnessCardState::Detecting
        | HarnessCardState::NeedsSetup
        | HarnessCardState::NotInstalled
        | HarnessCardState::NotSupported => HarnessAuthDisplay::None,
    }
}

pub fn is_default_eligible(harness: &HarnessDefinition, disabled_harnesses: &[String]) -> bool {
    crate::state::is_default_harness_eligible(harness, disabled_harnesses)
}

/// Resolves the single displayed Default harness ID for Settings (`Harnesses` and `Chats`),
/// sharing the exact same canonical resolver as `Ctrl+N`:
/// uses `configured_default_id` when installed/enabled, else falls back consistently to the
/// first eligible installed harness (never jumping to the current chat's transient harness).
pub fn resolve_displayed_default_harness_id<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
    configured_default_id: Option<&str>,
    _selected_harness_id: Option<&str>,
) -> Option<&'a str> {
    crate::state::resolve_default_agent_harness(
        configured_default_id,
        harnesses,
        disabled_harnesses,
    )
    .map(|h| h.id.as_str())
}

pub fn summarize_harnesses(
    harnesses: &[HarnessDefinition],
    disabled_harnesses: &[String],
) -> HarnessSummaryCounts {
    let mut counts = HarnessSummaryCounts {
        ready: 0,
        detecting: 0,
        needs_attention: 0,
        not_installed: 0,
    };
    for harness in harnesses
        .iter()
        .filter(|h| is_harness_visible_in_settings(h))
    {
        let enabled = !disabled_harnesses.iter().any(|id| id == &harness.id);
        match classify_harness_readiness(harness) {
            HarnessCardState::Ready if enabled => counts.ready += 1,
            HarnessCardState::Ready | HarnessCardState::NotSupported => {}
            HarnessCardState::Detecting => counts.detecting += 1,
            HarnessCardState::NeedsSignIn | HarnessCardState::NeedsSetup => {
                counts.needs_attention += 1;
            }
            HarnessCardState::NotInstalled => counts.not_installed += 1,
        }
    }
    counts
}

/// Returns harnesses eligible for the `Default Harness` quick-selector pill bar:
/// only visible, enabled, usable/installed/configured harnesses with real brand icons
/// (or explicitly user-added custom ACP agents). Never surfaces uninstalled or
/// observation-only generic-robot entries.
pub fn default_selector_harnesses<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Vec<&'a HarnessDefinition> {
    crate::state::eligible_default_harnesses(harnesses, disabled_harnesses)
}

pub fn visible_harnesses_grouped(
    harnesses: &[HarnessDefinition],
) -> (
    Vec<&HarnessDefinition>,
    Vec<&HarnessDefinition>,
    Vec<&HarnessDefinition>,
    Vec<&HarnessDefinition>,
) {
    let mut ready = Vec::new();
    let mut needs_attention = Vec::new();
    let mut not_installed = Vec::new();
    let mut not_supported = Vec::new();

    for harness in harnesses
        .iter()
        .filter(|h| is_harness_visible_in_settings(h))
    {
        match readiness_group(classify_harness_readiness(harness)) {
            HarnessReadinessGroup::Ready => ready.push(harness),
            HarnessReadinessGroup::NeedsAttention => needs_attention.push(harness),
            HarnessReadinessGroup::NotInstalled => not_installed.push(harness),
            HarnessReadinessGroup::NotSupported => not_supported.push(harness),
        }
    }

    let by_name = |a: &&HarnessDefinition, b: &&HarnessDefinition| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    };
    ready.sort_by(by_name);
    needs_attention.sort_by(by_name);
    not_installed.sort_by(by_name);
    not_supported.sort_by(by_name);
    (ready, needs_attention, not_installed, not_supported)
}

pub fn card_status_summary(harness: &HarnessDefinition, state: HarnessCardState) -> String {
    match state {
        HarnessCardState::Detecting => "Checking installed binary and version…".to_owned(),
        HarnessCardState::NotSupported if harness.install_state == "unavailable" => {
            "Found on this computer, but Sage can't start chats with it yet.".to_owned()
        }
        HarnessCardState::NotSupported => "Sage can't start chats with it yet.".to_owned(),
        HarnessCardState::NeedsSetup => harness
            .unavailable_reason
            .map(format_unavailable_reason)
            .unwrap_or("Found on disk, but setup is incomplete.")
            .to_owned(),
        HarnessCardState::NeedsSignIn => harness
            .sign_in
            .as_ref()
            .map(|si| {
                let hint = si.hint.trim();
                if hint.is_empty() {
                    "Sign in to discover models and start sessions.".to_owned()
                } else {
                    hint.to_owned()
                }
            })
            .unwrap_or_else(|| "Sign in to discover models and start sessions.".to_owned()),
        HarnessCardState::NotInstalled => {
            "Not installed yet. Install it or choose its location.".to_owned()
        }
        HarnessCardState::Ready => {
            let mut base = if harness.description.trim().is_empty() {
                "Ready for new chats.".to_owned()
            } else {
                harness.description.clone()
            };
            if harness.characterisation == Some(HarnessCharacterisation::NewerThanTested) {
                base.push_str(" Newer than Sage's tested baseline.");
            }
            base
        }
    }
}

pub fn format_unavailable_reason(reason: HarnessUnavailableReason) -> &'static str {
    match reason {
        HarnessUnavailableReason::PlatformUnsupported => {
            "This harness is not supported on this platform."
        }
        HarnessUnavailableReason::ObservationOnly => "Sage can't start chats with this agent yet.",
        HarnessUnavailableReason::AdmissionIncomplete => {
            "Harness binary found, but verification did not complete."
        }
        HarnessUnavailableReason::DriftDetected => {
            "Binary changed on disk; click Refresh discovery to re-verify."
        }
        HarnessUnavailableReason::AdapterAbsent => {
            "Required CLI package or bridge files were not found."
        }
        HarnessUnavailableReason::AdapterVersionUnreadable => {
            "Could not read a valid version from the executable."
        }
        HarnessUnavailableReason::NodeAbsent => "Node.js runtime was not found on PATH.",
        HarnessUnavailableReason::NodeVersionUnreadable => {
            "Could not read Node.js version from the detected runtime."
        }
        HarnessUnavailableReason::NodeEngineMismatch => {
            "Installed Node.js version does not satisfy this harness's engines.node requirement."
        }
        HarnessUnavailableReason::VersionTooOld => {
            "Installed CLI version is too old; update to a newer release."
        }
        HarnessUnavailableReason::CandidateInvalid => {
            "Executable path failed local security validation."
        }
        HarnessUnavailableReason::CapabilityProjectionUnavailable => {
            "Could not load protocol capabilities for this harness."
        }
        HarnessUnavailableReason::NoNativeAcpEndpoint => {
            "This CLI does not expose a compatible native ACP endpoint."
        }
        HarnessUnavailableReason::AcpProbeUncharacterised => {
            "Could not verify ACP compatibility with this binary."
        }
        HarnessUnavailableReason::BindingMissing => {
            "No runtime binding is registered for this harness."
        }
    }
}

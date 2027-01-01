//! Harness readiness classification, filtering, and plain-language summaries
//! shared by `settings/harnesses.rs`, `settings/harness_card.rs`, and `settings/harness_drawer.rs`.

use sage_db::provider_usage::ProviderUsageSummary;
use sage_domain::harness::{HarnessCharacterisation, HarnessDefinition, HarnessUnavailableReason};
use sage_workbench_store::HarnessOverride;

pub const CURATED_INSTALL_ORDER: [&str; 5] =
    ["claude-code", "codex", "antigravity", "pi", "opencode"];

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
            parts.push(format!("{} ready", self.ready));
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
        if parts.is_empty() {
            "No agents installed yet".to_owned()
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

pub fn is_harness_visible_in_settings(harness: &HarnessDefinition) -> bool {
    harness.unavailable_reason != Some(HarnessUnavailableReason::BindingMissing)
        && harness.source != "development"
}

fn harness_has_live_quota(
    harness: &HarnessDefinition,
    usage: Option<&ProviderUsageSummary>,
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
    usage: Option<&ProviderUsageSummary>,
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

/// Resolves the single displayed Default harness ID for Settings (`Harnesses` and `Chats`),
/// sharing the exact same canonical resolver as `Ctrl+N`:
/// uses `configured_default_id` when installed/enabled, else falls back consistently to the
/// first eligible installed harness (never jumping to the current chat's transient harness).
pub fn resolve_displayed_default_harness_id<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
    configured_default_id: Option<&str>,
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

    let mut visible: Vec<_> = harnesses
        .iter()
        .filter(|harness| is_harness_visible_in_settings(harness))
        .collect();
    visible.sort_by_cached_key(|harness| harness.name.to_ascii_lowercase());
    for harness in visible {
        match classify_harness_readiness(harness) {
            HarnessCardState::Ready | HarnessCardState::Detecting => ready.push(harness),
            HarnessCardState::NeedsSignIn | HarnessCardState::NeedsSetup => {
                needs_attention.push(harness);
            }
            HarnessCardState::NotInstalled => not_installed.push(harness),
            HarnessCardState::NotSupported => not_supported.push(harness),
        }
    }
    (ready, needs_attention, not_installed, not_supported)
}

fn has_saved_override(harness_id: &str, overrides: &[HarnessOverride]) -> bool {
    overrides.iter().any(|ov| {
        ov.harness_id == harness_id && (ov.binary_path.is_some() || ov.config_dir.is_some())
    })
}

fn is_supported_curated_spec(harness: &HarnessDefinition) -> bool {
    harness.unavailable_reason != Some(HarnessUnavailableReason::ObservationOnly)
        && sage_acp_core::known_harness_spec(&harness.id)
            .is_some_and(|spec| spec.binding_id.is_some())
}

fn curated_order_key(harness: &HarnessDefinition) -> (usize, String) {
    let rank = CURATED_INSTALL_ORDER
        .iter()
        .position(|id| *id == harness.id)
        .unwrap_or(CURATED_INSTALL_ORDER.len());
    (rank, harness.name.to_ascii_lowercase())
}

/// True only when a harness is installed/detected, needs sign-in/setup, is a custom ACP agent,
/// or has a user-saved override — strictly hiding uninstalled and `ObservationOnly` noise.
pub fn is_discovered_or_configured(
    harness: &HarnessDefinition,
    overrides: &[HarnessOverride],
) -> bool {
    if !is_harness_visible_in_settings(harness) {
        return false;
    }
    if harness.source == "custom" {
        return true;
    }
    match classify_harness_readiness(harness) {
        HarnessCardState::Ready
        | HarnessCardState::Detecting
        | HarnessCardState::NeedsSignIn
        | HarnessCardState::NeedsSetup => true,
        HarnessCardState::NotInstalled => {
            harness.unavailable_reason != Some(HarnessUnavailableReason::ObservationOnly)
                && has_saved_override(&harness.id, overrides)
        }
        HarnessCardState::NotSupported => false,
    }
}

/// Groups strictly discovered or user-configured harnesses into `(installed_or_detecting, needs_attention)`.
pub fn discovered_harnesses_grouped<'a>(
    harnesses: &'a [HarnessDefinition],
    overrides: &[HarnessOverride],
) -> (Vec<&'a HarnessDefinition>, Vec<&'a HarnessDefinition>) {
    let mut ready = Vec::new();
    let mut needs_attention = Vec::new();
    let mut discovered: Vec<_> = harnesses
        .iter()
        .filter(|h| is_discovered_or_configured(h, overrides))
        .collect();
    discovered.sort_by_cached_key(|h| curated_order_key(h));
    for harness in discovered {
        match classify_harness_readiness(harness) {
            HarnessCardState::Ready | HarnessCardState::Detecting => ready.push(harness),
            HarnessCardState::NeedsSignIn
            | HarnessCardState::NeedsSetup
            | HarnessCardState::NotInstalled => needs_attention.push(harness),
            HarnessCardState::NotSupported => {}
        }
    }
    (ready, needs_attention)
}

/// Curated, supported harnesses currently in `NotInstalled` state, ordered for the installer UI.
/// Never includes `ObservationOnly` harnesses (Cursor Agent, Gemini CLI, Oh My Pi).
pub fn installable_missing_harnesses(harnesses: &[HarnessDefinition]) -> Vec<&HarnessDefinition> {
    let mut missing: Vec<_> = harnesses
        .iter()
        .filter(|h| {
            is_harness_visible_in_settings(h)
                && classify_harness_readiness(h) == HarnessCardState::NotInstalled
                && is_supported_curated_spec(h)
                && sage_acp_core::known_harness_spec(&h.id)
                    .is_some_and(|spec| spec.install_command.is_some())
        })
        .collect();
    missing.sort_by_cached_key(|h| curated_order_key(h));
    missing
}

/// Curated, supported harnesses eligible for the `Locate binary…` picker in `AddHarnessModal`.
pub fn locatable_curated_harnesses(harnesses: &[HarnessDefinition]) -> Vec<&HarnessDefinition> {
    let mut list: Vec<_> = harnesses
        .iter()
        .filter(|h| {
            is_harness_visible_in_settings(h)
                && h.source != "custom"
                && is_supported_curated_spec(h)
        })
        .collect();
    list.sort_by_cached_key(|h| curated_order_key(h));
    list
}

/// True only when zero harnesses are discovered/configured (and none are currently detecting)
/// and at least one curated installer is available.
pub fn should_auto_expand_installer(
    harnesses: &[HarnessDefinition],
    overrides: &[HarnessOverride],
) -> bool {
    !harnesses
        .iter()
        .any(|h| is_discovered_or_configured(h, overrides))
        && !installable_missing_harnesses(harnesses).is_empty()
}

pub fn card_status_summary(harness: &HarnessDefinition, state: HarnessCardState) -> String {
    match state {
        HarnessCardState::Detecting => "Checking installed binary and version…".to_owned(),
        HarnessCardState::NotSupported if harness.install_state == "unavailable" => {
            "Found on this device, but Sage can't start chats with it yet.".to_owned()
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

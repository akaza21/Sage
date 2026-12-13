//! Four-state harness readiness classification, filtering, and plain-language summaries
//! shared by `settings/harnesses.rs`, `settings/harness_card.rs`, and `settings/harness_drawer.rs`.

use sage_domain::harness::{HarnessCharacterisation, HarnessDefinition, HarnessUnavailableReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessCardState {
    Ready,
    Detecting,
    NeedsSignIn,
    NeedsSetup,
    NotInstalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessReadinessGroup {
    Ready,
    NeedsAttention,
    NotInstalled,
}

pub fn classify_harness_readiness(harness: &HarnessDefinition) -> HarnessCardState {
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

pub const fn readiness_group(state: HarnessCardState) -> HarnessReadinessGroup {
    match state {
        HarnessCardState::Ready | HarnessCardState::Detecting => HarnessReadinessGroup::Ready,
        HarnessCardState::NeedsSignIn | HarnessCardState::NeedsSetup => {
            HarnessReadinessGroup::NeedsAttention
        }
        HarnessCardState::NotInstalled => HarnessReadinessGroup::NotInstalled,
    }
}

pub fn is_harness_visible_in_settings(harness: &HarnessDefinition) -> bool {
    harness.unavailable_reason != Some(HarnessUnavailableReason::BindingMissing)
        && harness.source != "development"
}

/// Returns harnesses eligible for the `Default Harness` quick-selector pill bar:
/// only visible, enabled, usable/installed/configured harnesses with real brand icons
/// (or explicitly user-added custom ACP agents). Never surfaces uninstalled or
/// observation-only generic-robot entries.
pub fn default_selector_harnesses<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Vec<&'a HarnessDefinition> {
    let mut items: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| is_harness_visible_in_settings(h))
        .filter(|h| !disabled_harnesses.iter().any(|id| id == &h.id))
        .filter(|h| {
            let state = classify_harness_readiness(h);
            let usable = matches!(
                state,
                HarnessCardState::Ready
                    | HarnessCardState::Detecting
                    | HarnessCardState::NeedsSignIn
            );
            usable && (h.brand.is_some() || h.source == "custom")
        })
        .collect();
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    items
}

pub fn visible_harnesses_grouped(
    harnesses: &[HarnessDefinition],
) -> (
    Vec<&HarnessDefinition>,
    Vec<&HarnessDefinition>,
    Vec<&HarnessDefinition>,
) {
    let mut ready = Vec::new();
    let mut needs_attention = Vec::new();
    let mut not_installed = Vec::new();

    for harness in harnesses
        .iter()
        .filter(|h| is_harness_visible_in_settings(h))
    {
        match readiness_group(classify_harness_readiness(harness)) {
            HarnessReadinessGroup::Ready => ready.push(harness),
            HarnessReadinessGroup::NeedsAttention => needs_attention.push(harness),
            HarnessReadinessGroup::NotInstalled => not_installed.push(harness),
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
    (ready, needs_attention, not_installed)
}

pub fn card_status_summary(harness: &HarnessDefinition, state: HarnessCardState) -> String {
    match state {
        HarnessCardState::Detecting => "Checking installed binary and version…".to_owned(),
        HarnessCardState::NeedsSetup => harness
            .unavailable_reason
            .map(format_unavailable_reason)
            .unwrap_or("Harness binary found, but setup or admission is incomplete.")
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
            "Not detected on PATH or standard install roots. Install it or locate the binary."
                .to_owned()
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
        HarnessUnavailableReason::ObservationOnly => {
            "Detected on disk; protocol integration is not yet enabled."
        }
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

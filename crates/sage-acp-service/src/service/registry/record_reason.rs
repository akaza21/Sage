use sage_domain::harness::HarnessUnavailableReason;

use super::{Admission, BindingRecord};

impl BindingRecord {
    pub fn unavailable_reason(&self) -> Option<HarnessUnavailableReason> {
        use sage_binding_acp::{
            AntigravityAdmissionUnavailable as Antigravity,
            OpenCodeAdmissionUnavailable as OpenCode,
        };
        use sage_binding_codex::CodexAdmissionUnavailable as Codex;
        match &self.admission {
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            Admission::Pi(binding) => binding
                .revalidate()
                .err()
                .map(|_| HarnessUnavailableReason::DriftDetected),
            Admission::Codex(admission) => admission.unavailable().map(|reason| match reason {
                Codex::IndependentAdmission => HarnessUnavailableReason::AdmissionIncomplete,
                Codex::Drift => HarnessUnavailableReason::DriftDetected,
                Codex::Projection(_) => HarnessUnavailableReason::CapabilityProjectionUnavailable,
            }),
            Admission::CustomAcp(admission) => {
                admission.unavailable().map(|reason| reason.reason())
            }
            Admission::ClaudeSdk(admission) => admission.unavailable().map(Into::into),
            Admission::OpenCode(admission) => admission.unavailable().map(|reason| match reason {
                OpenCode::DiscoveryPending => HarnessUnavailableReason::AdmissionIncomplete,
                OpenCode::Absent => HarnessUnavailableReason::CandidateInvalid,
                OpenCode::CandidateInvalid => HarnessUnavailableReason::CandidateInvalid,
                OpenCode::Drift => HarnessUnavailableReason::DriftDetected,
            }),
            Admission::Antigravity(admission) => {
                admission.unavailable().map(|reason| match reason {
                    Antigravity::DiscoveryPending => HarnessUnavailableReason::AdmissionIncomplete,
                    Antigravity::Absent
                    | Antigravity::VersionUnreadable
                    | Antigravity::CandidateInvalid => HarnessUnavailableReason::CandidateInvalid,
                    Antigravity::VersionUnsupported => HarnessUnavailableReason::VersionTooOld,
                    Antigravity::Drift => HarnessUnavailableReason::DriftDetected,
                })
            }
            Admission::PiNative(admission) => admission.unavailable().map(|reason| {
                use sage_binding_pi::native_admission::PiAdmissionUnavailable as Pi;
                match reason {
                    Pi::DiscoveryPending => HarnessUnavailableReason::AdmissionIncomplete,
                    Pi::Absent | Pi::PackageUnreadable | Pi::VersionUnreadable => {
                        HarnessUnavailableReason::CandidateInvalid
                    }
                    Pi::VersionUnsupported => HarnessUnavailableReason::VersionTooOld,
                    Pi::NodeAbsent => HarnessUnavailableReason::NodeAbsent,
                    Pi::NodeVersionUnreadable => HarnessUnavailableReason::NodeVersionUnreadable,
                    Pi::NodeEngineMismatch => HarnessUnavailableReason::NodeEngineMismatch,
                    Pi::Drift => HarnessUnavailableReason::DriftDetected,
                }
            }),
        }
    }

    pub fn refused_below(&self) -> Option<&'static str> {
        match &self.admission {
            Admission::ClaudeSdk(admission) => admission.refused_below(),
            Admission::Antigravity(admission) => admission.refused_below(),
            Admission::PiNative(admission) => admission.refused_below(),
            _ => None,
        }
    }
}

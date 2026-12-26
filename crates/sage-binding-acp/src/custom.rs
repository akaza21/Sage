use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use sage_acp_core::{CustomAcpAgent, MAX_CUSTOM_ACP_AGENTS, custom_acp_number};
use sage_domain::harness::HarnessUnavailableReason;

use super::{
    AdmittedStandardAcpBinding, StandardAcpBindingSource, StandardAcpCandidate,
    admission::{StandardAcpLaunchExtension, admit_extended},
    custom_executable::check_custom_executable,
    discovered::SignIn,
    profile::{StandardAcpClientCapabilities, StandardAcpProfile, StandardAcpVersionShape},
};

pub const CUSTOM_ACP_POLICY_ID: &str = "custom-acp";

const fn custom_profile(id: &'static str) -> StandardAcpProfile {
    StandardAcpProfile {
        harness_id: id,
        binding_id: id,
        version_probe_args: &[],
        version_shape: StandardAcpVersionShape::Unprobed,
        client_capabilities: StandardAcpClientCapabilities {
            read_text_file: false,
            write_text_file: true,
        },
        remediation: "Complete the agent's sign-in outside Sage, then try again.",
        agent_label: "The agent",
        refusal_label: "the harness",
        elicitation: true,
        authenticate_on_auth_required: true,
        close_characterised: false,
        ..StandardAcpProfile::PLAIN
    }
}

pub(crate) static CUSTOM_PROFILES: [StandardAcpProfile; MAX_CUSTOM_ACP_AGENTS] = [
    custom_profile("custom-acp-slot-1"),
    custom_profile("custom-acp-slot-2"),
    custom_profile("custom-acp-slot-3"),
    custom_profile("custom-acp-slot-4"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomAcpUnavailable {
    Pending,
    NotConfigured,
    ExecutableInvalid,
}

#[derive(Debug)]
struct Configured {
    agent: CustomAcpAgent,
    binding: Result<Arc<AdmittedStandardAcpBinding>, CustomAcpUnavailable>,
}

type Slot = Result<Configured, CustomAcpUnavailable>;

#[derive(Debug)]
pub struct CustomAcpRegistration {
    profile: &'static StandardAcpProfile,
    slot: Mutex<Slot>,
    pub sign_in: SignIn,
}

impl CustomAcpRegistration {
    pub fn startup(slot: usize) -> Option<Self> {
        Some(Self {
            profile: CUSTOM_PROFILES.get(slot.checked_sub(1)?)?,
            slot: Mutex::new(Err(CustomAcpUnavailable::Pending)),
            sign_in: SignIn::default(),
        })
    }

    pub fn profile(&self) -> &'static StandardAcpProfile {
        self.profile
    }

    pub fn apply(&self, agent: Option<&CustomAcpAgent>) {
        let mut slot = self.lock();
        if let Ok(held) = &*slot
            && held.binding.is_ok()
            && Some(&held.agent) == agent
        {
            return;
        }
        *slot = agent
            .filter(|agent| custom_acp_number(&agent.id).is_some())
            .map(|agent| Configured {
                binding: admit_agent(self.profile, agent),
                agent: agent.clone(),
            })
            .ok_or(CustomAcpUnavailable::NotConfigured);
        drop(slot);
        self.sign_in.clear();
    }

    pub fn agent_id(&self) -> Option<String> {
        self.lock().as_ref().ok().map(|held| held.agent.id.clone())
    }

    pub fn serves(&self, id: &str) -> bool {
        self.lock().as_ref().is_ok_and(|held| held.agent.id == id)
    }

    pub fn is_vacant(&self) -> bool {
        self.lock().is_err()
    }

    pub fn display_name(&self) -> Option<String> {
        self.lock()
            .as_ref()
            .ok()
            .map(|held| held.agent.name.clone())
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.lock().as_ref().ok()?.binding.clone().ok()
    }

    pub fn unavailable(&self) -> Option<CustomAcpUnavailable> {
        match &*self.lock() {
            Ok(held) => held.binding.as_ref().err().copied(),
            Err(unavailable) => Some(*unavailable),
        }
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedStandardAcpBinding>, CustomAcpUnavailable> {
        let mut slot = self.lock();
        let held = slot.as_mut().map_err(|unavailable| *unavailable)?;
        if !matches!(&held.binding, Ok(binding) if binding.revalidate().is_ok()) {
            held.binding = admit_agent(self.profile, &held.agent);
        }
        held.binding.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|poisoned| {
            let mut slot = poisoned.into_inner();
            *slot = Err(CustomAcpUnavailable::NotConfigured);
            slot
        })
    }
}

impl StandardAcpBindingSource for CustomAcpRegistration {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.refresh().ok()
    }

    fn sign_in(&self) -> Option<&SignIn> {
        Some(&self.sign_in)
    }
}

impl CustomAcpUnavailable {
    pub fn reason(self) -> HarnessUnavailableReason {
        match self {
            Self::Pending => HarnessUnavailableReason::AdmissionIncomplete,
            Self::NotConfigured | Self::ExecutableInvalid => {
                HarnessUnavailableReason::CandidateInvalid
            }
        }
    }
}

fn admit_agent(
    profile: &'static StandardAcpProfile,
    agent: &CustomAcpAgent,
) -> Result<Arc<AdmittedStandardAcpBinding>, CustomAcpUnavailable> {
    let path = PathBuf::from(&agent.executable);
    check_custom_executable(&path)
        .ok()
        .and_then(|_| StandardAcpCandidate::measure(path, ""))
        .and_then(|candidate| {
            let extension = StandardAcpLaunchExtension {
                args: agent.args.clone(),
                saved_env_names: agent.saved_env_names.clone(),
            };
            admit_extended(profile, &agent.id, candidate, extension).ok()
        })
        .ok_or(CustomAcpUnavailable::ExecutableInvalid)
}

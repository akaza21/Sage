use std::{ffi::OsString, path::PathBuf, sync::Arc};

use sha2::{Digest, Sha256};

use sage_acp_core::{
    AdapterRuntimeError, Admission, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs,
    LaunchSpec, OrAdapterError, ReleaseVersion, characterise_against, contained_launch_spec,
    digest_from_hex, digest_identity, hex, inherited_environment, set_variable,
};
use sage_acp_core::{DiscoveredPiLaunch, PiLaunchDiscovery};
use sage_domain::harness::HarnessCharacterisation;

pub const PI_BINDING_ID: &str = "pi-rpc";
const BINDING_DIGEST_DOMAIN: &[u8] = b"sage:pi-rpc:native:v1:";
const PI_BRIDGE_ARGS: [&str; 4] = ["--mode", "rpc", "--no-builtin-tools", "--no-themes"];

pub(crate) fn pi_launch_args(bridge: PathBuf) -> Vec<OsString> {
    let mut args: Vec<OsString> = PI_BRIDGE_ARGS.map(OsString::from).into();
    args.extend([OsString::from("--extension"), bridge.into_os_string()]);
    args
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PiAdmissionUnavailable {
    #[error("Pi discovery is still in progress")]
    DiscoveryPending,
    #[error("Pi is not installed")]
    Absent,
    #[error("the Pi package or its version could not be read")]
    PackageUnreadable,
    #[error("Node.js required by Pi is not installed")]
    NodeAbsent,
    #[error("the discovered Node.js version could not be read")]
    NodeVersionUnreadable,
    #[error("the discovered Node.js does not satisfy Pi's engine")]
    NodeEngineMismatch,
    #[error("the installed Pi version could not be read")]
    VersionUnreadable,
    #[error("the installed Pi version is older than Sage supports")]
    VersionUnsupported,
    #[error("the discovered Pi package or Node runtime changed after admission")]
    Drift,
}

#[derive(Debug)]
pub struct AdmittedPiBinding {
    launch: DiscoveredPiLaunch,
    node_byte_len: u64,
    binding_digest: [u8; 32],
    binding_digest_hex: String,
}

fn engine_satisfied(engine: &str, node_version: &str) -> Option<bool> {
    let node = sage_acp_core::parse_node_version(node_version)?;
    sage_acp_core::satisfies(engine, node)
}

pub(crate) fn version_admitted(version: &str) -> bool {
    characterise_against(version, sage_acp_core::BRIDGE_PI_VERSION).runs_tested_features()
}

impl AdmittedPiBinding {
    fn admit(launch: DiscoveredPiLaunch) -> Result<Self, PiAdmissionUnavailable> {
        if ReleaseVersion::parse(&launch.package_version).is_none() {
            return Err(PiAdmissionUnavailable::VersionUnreadable);
        }
        if !version_admitted(&launch.package_version) {
            return Err(PiAdmissionUnavailable::VersionUnsupported);
        }
        match engine_satisfied(&launch.node_engine, &launch.node_version) {
            Some(true) => {}
            Some(false) => return Err(PiAdmissionUnavailable::NodeEngineMismatch),
            None => return Err(PiAdmissionUnavailable::PackageUnreadable),
        }
        let node_byte_len = std::fs::metadata(&launch.node_path)
            .map_err(|_| PiAdmissionUnavailable::NodeVersionUnreadable)?
            .len();
        let binding_digest: [u8; 32] = Sha256::new()
            .chain_update(BINDING_DIGEST_DOMAIN)
            .chain_update(super::bridge::install::SOURCE)
            .chain_update(launch.package_version.as_bytes())
            .chain_update(launch.entrypoint_sha256.as_bytes())
            .chain_update(launch.node_sha256.as_bytes())
            .finalize()
            .into();
        Ok(Self {
            launch,
            node_byte_len,
            binding_digest_hex: hex(&binding_digest),
            binding_digest,
        })
    }

    pub fn binding_digest(&self) -> [u8; 32] {
        self.binding_digest
    }
    pub fn binding_digest_hex(&self) -> &str {
        &self.binding_digest_hex
    }
    pub fn artifact_digest(&self) -> &str {
        &self.launch.entrypoint_sha256
    }
    pub(super) fn probe_launch(&self) -> (&PathBuf, &PathBuf) {
        (&self.launch.node_path, &self.launch.entrypoint_path)
    }
    pub fn harness_version(&self) -> &str {
        &self.launch.package_version
    }
    pub fn characterisation(&self) -> HarnessCharacterisation {
        characterise_against(&self.launch.package_version, super::PI_VERSION)
    }

    pub fn revalidate(&self) -> Result<(), PiAdmissionUnavailable> {
        let same = |path: &PathBuf, expected: &str| {
            sage_acp_core::cached_sha256_file(path).as_deref() == Some(expected)
        };
        if same(&self.launch.entrypoint_path, &self.launch.entrypoint_sha256)
            && same(&self.launch.node_path, &self.launch.node_sha256)
        {
            Ok(())
        } else {
            Err(PiAdmissionUnavailable::Drift)
        }
    }

    pub(crate) fn launch_spec_for_model(
        &self,
        epoch: u64,
        root: sage_project::ProjectRootAuthority,
        artifact_tools: bool,
        agents_tools: bool,
        launch_model: Option<&str>,
        launch_thinking: Option<&str>,
    ) -> Result<LaunchSpec, AdapterRuntimeError> {
        self.revalidate().or_launch_unavailable()?;
        root.revalidate().or_launch_unavailable()?;
        let node_sha256 = digest_from_hex(&self.launch.node_sha256).or_launch_unavailable()?;
        let identity = digest_identity(self.binding_digest);
        let mut fixed_args = vec![self.launch.entrypoint_path.clone().into_os_string()];
        fixed_args.extend(pi_launch_args(
            super::bridge::install::installed(self.harness_version()).or_launch_unavailable()?,
        ));
        if let Some(model) = launch_model {
            append_model_args(&mut fixed_args, model);
        }
        if let Some(thinking) = launch_thinking
            && crate::translator::valid_thinking_level(thinking)
        {
            fixed_args.extend([OsString::from("--thinking"), OsString::from(thinking)]);
        }
        Ok(contained_launch_spec(
            identity,
            epoch,
            ArtifactExpectation::new(
                identity,
                self.launch.node_path.clone(),
                node_sha256,
                self.node_byte_len,
            )
            .or_launch_unavailable()?,
            BoundedOsArgs::new(fixed_args).or_launch_unavailable()?,
            BoundedEnvironment::new({
                let mut env = inherited_environment();
                if artifact_tools {
                    set_variable(&mut env, "SAGE_ARTIFACT_TOOLS", "1");
                    if let Ok(schema) = serde_json::to_string(&sage_acp_core::artifact_mcp_tools())
                    {
                        set_variable(&mut env, "SAGE_ARTIFACT_TOOLS_SCHEMA", &schema);
                    }
                }
                if agents_tools {
                    set_variable(&mut env, "SAGE_AGENTS_TOOLS", "1");
                }
                env
            })
            .or_launch_unavailable()?,
            root,
        ))
    }
}

fn append_model_args(args: &mut Vec<OsString>, model: &str) {
    if model.is_empty() || model.starts_with('-') || model.contains('\0') {
        return;
    }
    if let Some((provider, id)) = model.split_once(':')
        && !provider.is_empty()
        && !id.is_empty()
        && !provider.starts_with('-')
        && !id.starts_with('-')
    {
        args.extend([
            OsString::from("--provider"),
            OsString::from(provider),
            OsString::from("--model"),
            OsString::from(id),
        ]);
        return;
    }
    args.extend([OsString::from("--model"), OsString::from(model)]);
}

#[derive(Debug)]
pub struct PiBindingRegistration {
    state: Admission<AdmittedPiBinding, PiAdmissionUnavailable>,
}

impl PiBindingRegistration {
    pub fn startup() -> Self {
        Self {
            state: Admission::new(
                Err(PiAdmissionUnavailable::DiscoveryPending),
                PiAdmissionUnavailable::Drift,
            ),
        }
    }

    pub fn apply_discovery(&self, discovery: PiLaunchDiscovery) {
        self.state.set(match discovery {
            PiLaunchDiscovery::Absent => Err(PiAdmissionUnavailable::Absent),
            PiLaunchDiscovery::PackageUnreadable => Err(PiAdmissionUnavailable::PackageUnreadable),
            PiLaunchDiscovery::NodeAbsent => Err(PiAdmissionUnavailable::NodeAbsent),
            PiLaunchDiscovery::NodeVersionUnreadable => {
                Err(PiAdmissionUnavailable::NodeVersionUnreadable)
            }
            PiLaunchDiscovery::Present(launch) => AdmittedPiBinding::admit(*launch).map(Arc::new),
        });
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedPiBinding>, PiAdmissionUnavailable> {
        self.state.current()?;
        self.state
            .recheck(|binding| binding.revalidate().is_ok())
            .map_err(|_| PiAdmissionUnavailable::Drift)
    }

    pub fn is_available(&self) -> bool {
        self.state.is_available()
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedPiBinding>> {
        self.state.current().ok()
    }

    pub fn launch_models(&self, probe: bool) -> Option<Vec<sage_domain::harness::ModelOption>> {
        let binding = self.admitted()?;
        if probe {
            super::probe::models(&binding)
        } else {
            super::probe::known_models(&binding)
        }
    }

    pub fn invalidate_models_cache(&self) {
        if let Some(binding) = self.admitted() {
            super::probe::invalidate_models_cache(binding.binding_digest());
        }
    }

    pub fn unavailable(&self) -> Option<PiAdmissionUnavailable> {
        self.state.unavailable()
    }

    pub fn refused_below(&self) -> Option<&'static str> {
        (self.unavailable() == Some(PiAdmissionUnavailable::VersionUnsupported))
            .then_some(sage_acp_core::BRIDGE_PI_VERSION)
    }

    #[cfg(test)]
    pub(crate) fn from_discovery_for_test(discovery: PiLaunchDiscovery) -> Self {
        let registration = Self::startup();
        registration.apply_discovery(discovery);
        registration
    }
}

#[cfg(test)]
#[path = "native_admission_tests.rs"]
mod tests;

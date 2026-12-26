use std::{fmt::Debug, path::Path, sync::Arc};

use sage_acp_core::{Admission, InstalledHarness};
use sage_acp_protocol::usage::{UsageCell, UsageProbeOutcome, UsageSnapshot};
use sage_domain::harness::ModelOption;

use super::{AdmittedStandardAcpBinding, SignIn, StandardAcpBindingSource};

pub trait DiscoveredAgent: Copy + Debug + Send + Sync {
    const PENDING: Self;
    const ABSENT: Self;
    const DRIFT: Self;
    const HAS_USAGE: bool = false;

    fn admit(
        executable: &Path,
        version: Option<&str>,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, Self>;

    fn refused_below(self) -> Option<&'static str> {
        None
    }

    fn models(_: &AdmittedStandardAcpBinding, _probe: bool) -> Option<Vec<ModelOption>> {
        None
    }

    fn known_usage(_: &AdmittedStandardAcpBinding) -> Option<UsageSnapshot> {
        None
    }

    fn probe_usage(_: &AdmittedStandardAcpBinding) -> UsageProbeOutcome {
        UsageProbeOutcome::TransientFailure
    }
}

#[derive(Debug)]
pub struct DiscoveredRegistration<E> {
    core: Admission<AdmittedStandardAcpBinding, E>,
    pub sign_in: SignIn,
}

impl<E: DiscoveredAgent> DiscoveredRegistration<E> {
    fn new(start: Result<Arc<AdmittedStandardAcpBinding>, E>) -> Self {
        Self {
            core: Admission::new(start, E::DRIFT),
            sign_in: SignIn::default(),
        }
    }

    pub fn startup() -> Self {
        Self::new(Err(E::PENDING))
    }

    pub fn apply_discovery(&self, discovered: Option<&InstalledHarness>) {
        self.core.set(
            discovered
                .ok_or(E::ABSENT)
                .and_then(|found| E::admit(&found.executable, found.version.as_deref())),
        );
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedStandardAcpBinding>, E> {
        self.core.recheck(|binding| binding.revalidate().is_ok())
    }

    pub fn is_available(&self) -> bool {
        self.core.is_available()
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.core.current().ok()
    }

    pub fn unavailable(&self) -> Option<E> {
        self.core.unavailable()
    }

    pub fn refused_below(&self) -> Option<&'static str> {
        self.unavailable()?.refused_below()
    }

    pub fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        E::models(&*self.admitted()?, probe)
    }

    pub fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        E::known_usage(&*self.admitted()?)
    }

    pub fn probe_usage_outcome(&self) -> UsageProbeOutcome {
        self.admitted()
            .map_or(UsageProbeOutcome::TransientFailure, |binding| {
                E::probe_usage(&binding)
            })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admitted_for_test(executable: &Path, version: &str) -> Self {
        Self::new(Ok(
            E::admit(executable, Some(version)).expect("test agent must admit")
        ))
    }
}

impl<E: DiscoveredAgent> StandardAcpBindingSource for DiscoveredRegistration<E> {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.refresh().ok()
    }

    fn sign_in(&self) -> Option<&SignIn> {
        Some(&self.sign_in)
    }

    fn usage_cell(&self) -> Option<Arc<UsageCell>> {
        E::HAS_USAGE.then(|| {
            let cell = UsageCell::default();
            if let Some(snapshot) = self.known_probed_usage() {
                cell.replace(snapshot);
            }
            Arc::new(cell)
        })
    }
}

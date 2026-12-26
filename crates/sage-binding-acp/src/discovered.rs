use std::{
    fmt::Debug,
    path::Path,
    sync::{Arc, Mutex},
};

use sage_acp_core::{Admission, InstalledHarness};
use sage_acp_protocol::usage::UsageCell;
use sage_core::sync::lock;
use sage_domain::harness::OfferedAuthMethod;

use super::{AdmittedStandardAcpBinding, StandardAcpBindingSource};

const NOTICE_CHARS: usize = 480;

type Recorded = (Option<String>, Vec<OfferedAuthMethod>);

#[derive(Debug, Default)]
pub struct SignIn(Mutex<Recorded>);

impl SignIn {
    pub fn record(&self, notice: &str, methods: Vec<OfferedAuthMethod>) {
        *lock(&self.0) = (Some(notice.chars().take(NOTICE_CHARS).collect()), methods);
    }

    pub fn recorded(&self) -> Recorded {
        lock(&self.0).clone()
    }

    pub fn clear(&self) {
        *lock(&self.0) = Recorded::default();
    }
}

pub trait DiscoveredAgent: Copy + Debug + Send + Sync {
    const PENDING: Self;
    const ABSENT: Self;
    const DRIFT: Self;

    fn admit(
        executable: &Path,
        version: Option<&str>,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, Self>;

    fn usage_cell(_registration: &DiscoveredRegistration<Self>) -> Option<Arc<UsageCell>> {
        None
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
        E::usage_cell(self)
    }
}

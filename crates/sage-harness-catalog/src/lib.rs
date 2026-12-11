use std::sync::Arc;

mod builtin_commands;
mod catalog_definition;
mod catalog_lifecycle;
mod claude_auth;
mod curated_entries;
mod custom_acp;
mod discovery_state;
mod draft_commands;
mod install_state;
mod model_options;
mod persisted_binding;
mod published_releases;
mod updates;
mod version_details;

use discovery_state::DiscoveryState;
use published_releases::PublishedReleases;

use sage_acp_service::BindingRegistry;
use sage_domain::harness::HarnessInstallState;

pub use claude_auth::native_claude_executable;
pub use draft_commands::record_draft_commands;
pub use updates::{PublishedRelease, UpdateSource, published_releases, update_sources};

pub const SIMULATOR_DEFAULT_MODEL_ID: &str = "sim-fast";
pub const SIMULATOR_DEEP_MODEL_ID: &str = "sim-deep";

pub fn simulator_in_catalog() -> bool {
    cfg!(any(test, feature = "test-support"))
        || std::env::var_os("SAGE_SHOW_TEST_HARNESSES").as_deref()
            == Some(std::ffi::OsStr::new("1"))
}

pub(crate) fn simulator_admission(in_catalog: bool) -> Option<HarnessInstallState> {
    in_catalog.then_some(HarnessInstallState::Available)
}

#[derive(Debug, Clone)]
pub struct HarnessCatalog {
    pub(crate) registry: Arc<BindingRegistry>,
    pub(crate) discovered: DiscoveryState,
    pub(crate) published: PublishedReleases,
    pub(crate) rediscovery: Arc<std::sync::Mutex<()>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) presence_override: Option<bool>,
    #[cfg(all(windows, feature = "fixture"))]
    pub(crate) characterization_available: bool,
}

impl Default for HarnessCatalog {
    fn default() -> Self {
        Self::with_registry(Arc::new(BindingRegistry::default()))
    }
}

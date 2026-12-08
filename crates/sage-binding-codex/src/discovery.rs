mod diagnostics;
mod probe;
mod protocol;
mod runner;
pub(crate) mod schema;
mod transport;
mod usage_probe;

pub use probe::CodexModelCatalog;
pub use protocol::{CodexDiscoveryProtocol, DiscoveryRequest};
pub use runner::{CodexDiscoveryDeadline, CodexDiscoveryRunError, DiscoveryZeroProcess};
pub use runner::{DiscoveryTransport, RevalidationCheckpoint, run_discovery_protocol};
pub use transport::{
    AdmittedDiscovery, CodexProcessTransport, ProcessLaunchPolicy, discover_admitted,
};
pub(crate) use types::ProtocolProgress;
pub use types::{
    CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryError, CodexDiscoveryModel,
    CodexModelSnapshot,
};
mod types;

#[cfg(test)]
mod tests;

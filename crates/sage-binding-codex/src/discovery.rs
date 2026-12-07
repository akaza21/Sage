mod diagnostics;
mod probe;
mod protocol;
mod runner;
pub(crate) mod schema;
mod transport;
mod usage_probe;

pub(crate) use probe::CodexModelCatalog;
pub use protocol::CodexDiscoveryProtocol;
pub(crate) use protocol::DiscoveryRequest;
pub use runner::{CodexDiscoveryDeadline, CodexDiscoveryRunError, DiscoveryZeroProcess};
pub use runner::{DiscoveryTransport, RevalidationCheckpoint, run_discovery_protocol};
pub use transport::{
    AdmittedDiscovery, CodexProcessTransport, ProcessLaunchPolicy, discover_admitted,
};
pub use types::{
    CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryModel, CodexModelSnapshot,
};
pub(crate) use types::{CodexDiscoveryError, ProtocolProgress};
mod types;

#[cfg(test)]
mod tests;

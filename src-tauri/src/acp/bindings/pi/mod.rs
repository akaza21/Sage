//! Only the exact bundled bridge can expose Rust-managed write tools; all writes require a
//! current permission decision and a contained target.

pub(crate) mod bridge;
mod chrome;
mod decode;
mod dense;
#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub(crate) mod fixture_admission;
#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub(crate) mod fixture_runtime;
#[cfg(all(test, windows, feature = "acp-fixture", debug_assertions))]
mod fixture_tests;
mod manifest;
pub(crate) use manifest::known_commands;
pub(crate) mod native_admission;
pub(crate) mod native_runtime;
mod probe;
mod protocol;
mod runtime;
mod title_launch;
mod title_reply;
pub(in crate::acp::bindings) mod title_request;
mod translator;

#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub use manifest::PI_SOURCE_COMMIT;
pub use manifest::{PI_PACKAGE, PI_VERSION};
pub use protocol::{
    AdapterError, AdapterOutput, ModelSummary, NativeCommand, NativeRequest, Operation, Outbound,
    StateSnapshot, TerminalOutcome, ToolOutcome, session_file_key,
};
pub(crate) use runtime::{PiLaunch, PiRuntime};
pub use translator::PiTranslator;

#[cfg(test)]
mod tests;

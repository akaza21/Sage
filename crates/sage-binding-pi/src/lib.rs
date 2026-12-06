#![warn(unreachable_pub)]

pub mod bridge;
mod chrome;
mod decode;
mod dense;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub mod fixture_admission;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub mod fixture_runtime;
mod manifest;
pub use manifest::known_commands;
pub mod native_admission;
pub mod native_runtime;
mod probe;
mod protocol;
mod runtime;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod title_launch;
mod title_reply;
pub mod title_request;
mod translator;

#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub use manifest::PI_SOURCE_COMMIT;
pub use manifest::PI_VERSION;
pub use protocol::{
    AdapterError, AdapterOutput, ModelSummary, NativeCommand, NativeRequest, Operation, Outbound,
    StateSnapshot, TerminalOutcome, ToolOutcome, session_file_key,
};
pub use runtime::{PiLaunch, PiRuntime};
pub use translator::PiTranslator;

#[cfg(test)]
mod tests;

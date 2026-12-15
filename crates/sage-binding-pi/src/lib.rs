pub mod bridge;
mod chrome;
mod decode;
mod dense;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub mod fixture_admission;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
mod fixture_runtime;
mod manifest;
pub use manifest::known_commands;
pub mod native_admission;
mod native_runtime;
mod probe;
mod protocol;
mod runtime;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod title_launch;
mod title_reply;
mod title_request;
mod translator;

#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub use fixture_runtime::PiFixtureRuntimeFactory;
#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub(crate) use manifest::PI_SOURCE_COMMIT;
pub use manifest::PI_VERSION;
pub use native_runtime::PiNativeRuntimeFactory;
pub use probe::launch_effort_option;
pub use protocol::{AdapterError, NativeRequest, Operation, Outbound};
pub(crate) use protocol::{
    AdapterOutput, ModelSummary, NativeCommand, StateSnapshot, TerminalOutcome, ToolOutcome,
    session_file_key,
};
pub(crate) use runtime::PiLaunch;
pub use runtime::PiRuntime;
pub use title_reply::read_title as parse_title_reply_stream;
#[cfg(any(test, feature = "test-support"))]
pub use title_request::TITLE_ARGS;
pub(crate) use translator::PiTranslator;

#[cfg(test)]
mod tests;

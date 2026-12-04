mod acquire;
mod host;
mod io;
pub(in crate::acp::service) mod lease;
mod pool;
mod teardown;
mod transport;

pub(super) use acquire::AcquiredCodexPipes;
pub(in crate::acp::service) use pool::CodexSharedHostPool;
pub(in crate::acp::service) use transport::CodexStdin;
pub(super) use transport::CodexStdout;

#[cfg(all(test, windows))]
mod tests;

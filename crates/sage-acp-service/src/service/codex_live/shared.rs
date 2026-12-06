mod acquire;
mod host;
mod io;
pub(in crate::service) mod lease;
mod pool;
mod teardown;
pub(super) mod transport;
mod types;

pub(super) use acquire::AcquiredCodexPipes;
pub(in crate::service) use pool::CodexSharedHostPool;
pub(in crate::service) use transport::CodexStdin;
pub(super) use transport::CodexStdout;

#[cfg(all(test, windows))]
mod tests;

mod authority;
mod backend;
mod output;
mod port;
mod types;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;

pub use authority::{ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture};
#[cfg(feature = "test-support")]
pub use backend::{TerminalFactory, TerminalProcess, TerminalSpawnFailure};
pub use output::TerminalOutputBuffer;
pub use port::TerminalSessionPort;
pub use types::{
    CTRL_C, CreatedTerminal, INPUT_BYTES, MAX_COLUMNS, MAX_GLOBAL, MAX_PER_CHAT, MAX_PER_PROJECT,
    MAX_ROWS, OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES, OUTPUT_PAGE_BYTES, ShellFault,
    TerminalError, TerminalHandle, TerminalOutputPage, TerminalRevision, TerminalScope,
    TerminalSessionId,
};

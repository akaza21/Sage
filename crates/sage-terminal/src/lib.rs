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
    CreatedTerminal, INPUT_BYTES, InputChunks, MAX_COLUMNS, MAX_REMOTE_WRITE_BATCH_BYTES, MAX_ROWS,
    OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES, OUTPUT_PAGE_BYTES, ShellFault,
    TerminalDimensions, TerminalError, TerminalHandle, TerminalOutputPage, TerminalRevision,
    TerminalScope, TerminalSessionId, split_input_chunks, utf8_chunk_end,
};

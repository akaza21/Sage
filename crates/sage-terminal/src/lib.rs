mod authority;
mod backend;
mod output;
mod port;
mod stream;
mod types;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;
mod wire;

pub use authority::{ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture};
#[cfg(feature = "test-support")]
pub use backend::{TerminalFactory, TerminalProcess, TerminalSpawnFailure};
pub use output::TerminalOutputBuffer;
pub use port::TerminalSessionPort;
pub use stream::run_push_pipeline;
pub use types::{
    CreatedTerminal, INPUT_BYTES, MAX_COLUMNS, MAX_GLOBAL, MAX_PER_CHAT, MAX_PER_PROJECT,
    MAX_PUSH_QUEUE, MAX_ROWS, OUTPUT_BYTES, OUTPUT_CHUNK_BYTES, OUTPUT_LINES, OUTPUT_PAGE_BYTES,
    PUSH_COALESCE_WINDOW, TERMINAL_OUTPUT_EVENT, TerminalError, TerminalEventSink, TerminalHandle,
    TerminalOutputPage, TerminalOutputPushEvent, TerminalRevision, TerminalScope,
    TerminalSessionId,
};
pub use wire::{
    CloseRequest, CreateRequest, HandleResponse, HandleWire, ReadRequest, ReadResponse,
    ResizeRequest, ScopeWire, TerminalIpcError, WriteRequest, check_platform_available,
    parse_decimal,
};

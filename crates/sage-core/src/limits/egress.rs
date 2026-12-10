use super::LIMITS;

/// Maximum encoded wire bytes (including trailing newline) of a single control
/// egress frame (cancel, permission allow/deny).
pub const CONTROL_ITEM_BYTES: usize = 32 * 1024;

/// Maximum encoded wire bytes (including trailing newline) of a downgraded
/// protocol error reply placed into a reserved error slot.
pub const ERROR_REPLY_MAX_BYTES: usize = 1024;

/// Maximum encoded wire bytes (including trailing newline) of a single normal
/// harness reply (`fs/read_text_file`, `fs/write_text_file`, elicitation).
pub const REPLY_ITEM_BYTES: usize = LIMITS.wire.frame_bytes as usize + 1;

/// Maximum number of non-error replies retained in the dedicated reply lane at
/// once.
pub const REPLY_LANE_FRAMES: usize = 8;

/// Byte budget of the dedicated reply lane: fits two maximum-size wire replies
/// back-to-back without crowding out control, prompt, or data frames.
pub const REPLY_LANE_BYTES: usize = 2 * REPLY_ITEM_BYTES;

/// Reserved error-reply slots guaranteed for server-request error downgrades
/// (at least one slot per concurrent server request permitted per session).
pub const REPLY_ERROR_SLOTS: usize = LIMITS.queues.server_requests_per_session as usize;

/// Total byte allowance of the reserved reply error slots.
pub const REPLY_ERROR_BYTES: usize = REPLY_ERROR_SLOTS * ERROR_REPLY_MAX_BYTES;

/// Worst-case JSON-RPC envelope overhead surrounding a client file-read reply.
pub const REPLY_ENVELOPE_MAX: usize = 4 * 1024;

/// Per-batch reply egress byte budget (admits a single full-size wire reply).
pub const BATCH_REPLY_EGRESS_BYTES: usize = REPLY_ITEM_BYTES;

/// Raw file read byte ceiling served to a harness via `fs/read_text_file`.
pub const MAX_CLIENT_READ_BYTES: usize = 512 * 1024;

/// Raw file write byte ceiling accepted from a harness via `fs/write_text_file`.
pub const MAX_CLIENT_WRITE_BYTES: usize = 512 * 1024;

/// Single shared byte ceiling for an unterminated or oversized inbound line
/// before the transport framer fails closed.
pub const UNTERMINATED_LINE_BYTES: usize = 256 * 1024 * 1024;

/// Combined worst-case egress queue byte budget across data+control and the
/// dedicated reply lane (including reserved error slots).
pub const EGRESS_WITH_REPLY_LANE_BYTES: usize =
    LIMITS.queues.egress_bytes as usize + REPLY_LANE_BYTES + REPLY_ERROR_BYTES;

use super::{
    BATCH_REPLY_EGRESS_BYTES, CONTROL_ITEM_BYTES, EGRESS_WITH_REPLY_LANE_BYTES,
    ERROR_REPLY_MAX_BYTES, LIMITS, MAX_CLIENT_READ_BYTES, MAX_CLIENT_WRITE_BYTES,
    REPLY_ENVELOPE_MAX, REPLY_ERROR_BYTES, REPLY_ERROR_SLOTS, REPLY_ITEM_BYTES, REPLY_LANE_BYTES,
    UNTERMINATED_LINE_BYTES,
};

// Compile-time limit invariants locking Plane A / Plane B egress, wire, and
// journal relationships across crates.
const _: () = assert!(ERROR_REPLY_MAX_BYTES <= CONTROL_ITEM_BYTES);
const _: () = assert!(REPLY_ITEM_BYTES == LIMITS.wire.frame_bytes as usize + 1);
const _: () = assert!(REPLY_LANE_BYTES >= REPLY_ITEM_BYTES);
const _: () = assert!(BATCH_REPLY_EGRESS_BYTES >= REPLY_ITEM_BYTES);
const _: () = assert!(REPLY_ERROR_SLOTS as u64 >= LIMITS.queues.server_requests_per_session);
const _: () = assert!(MAX_CLIENT_READ_BYTES + REPLY_ENVELOPE_MAX <= REPLY_ITEM_BYTES);
const _: () = assert!(MAX_CLIENT_WRITE_BYTES <= LIMITS.wire.frame_bytes as usize);
const _: () = assert!(
    EGRESS_WITH_REPLY_LANE_BYTES
        >= LIMITS.queues.egress_control_bytes_inside_total as usize
            + REPLY_LANE_BYTES
            + REPLY_ERROR_BYTES
);
const _: () =
    assert!(LIMITS.wire.normalized_item_bytes <= LIMITS.queues.journal_bytes_per_transaction);
const _: () = assert!(UNTERMINATED_LINE_BYTES >= LIMITS.wire.frame_bytes as usize);

pub const MAX_DIRTY_BUFFERS: i64 = 16;
pub const MAX_TOTAL_DIRTY_BYTES: i64 = 128 * 1024 * 1024;
pub const MAX_TOTAL_DIRTY_METADATA_BYTES: i64 = 1024 * 1024;
pub const MAX_OPEN_TABS: usize = 64;
/// Every thread that isn't archived keeps a tab row beside the open tabs of other kinds.
pub const MAX_RESTORED_TABS: usize =
    sage_core::limits::LIMITS.durable.chats_per_project as usize + MAX_OPEN_TABS;

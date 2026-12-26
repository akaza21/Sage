/// Whole-source cap for a bounded workspace text read, and its exact `+1`
/// disk probe.
pub const ACP_READ_TEXT_SOURCE_BYTES: usize = 2 * 1024 * 1024;
pub const ACP_READ_TEXT_PROBE_BYTES: usize = ACP_READ_TEXT_SOURCE_BYTES + 1;

pub const PACKAGE_MANIFEST_BYTES: u64 = 256 * 1_024;
pub const PACKAGE_SCRIPT_BYTES: usize = 4_096;

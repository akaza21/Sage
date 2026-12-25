limits! {
    PreviewLimits, PREVIEW_LIMITS {
        manifest_bytes: u64 = 256 * 1_024,
        script_bytes: u64 = 4_096,
        process_termination_deadline_ms: u64 = 5_000,
    }
}

/// Whole-source cap for a bounded workspace text read, and its exact `+1`
/// disk probe.
pub const ACP_READ_TEXT_SOURCE_BYTES: usize = 2 * 1024 * 1024;
pub const ACP_READ_TEXT_PROBE_BYTES: usize = ACP_READ_TEXT_SOURCE_BYTES + 1;

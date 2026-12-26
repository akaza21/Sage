/// The identity of a running root process, observed after the supervisor has
/// verified its executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentityReceipt {
    pub runtime_epoch: u64,
    pub process_id: u32,
    pub creation_time_filetime_100ns: u64,
    pub executable_sha256: [u8; 32],
    pub executable_bytes: u64,
    pub canonical_image_path: std::path::PathBuf,
}

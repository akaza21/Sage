/// Immutable identity observed through the retained root-process handle after
/// the executable image has passed supervisor verification.
#[cfg(any(debug_assertions, feature = "diagnostics"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentityReceipt {
    runtime_epoch: u64,
    process_id: u32,
    creation_time_filetime_100ns: u64,
    executable_sha256: [u8; 32],
    executable_bytes: u64,
    canonical_image_path: std::path::PathBuf,
}

#[cfg(any(debug_assertions, feature = "diagnostics"))]
impl ProcessIdentityReceipt {
    pub(super) fn new(
        runtime_epoch: u64,
        process_id: u32,
        creation_time_filetime_100ns: u64,
        executable_sha256: [u8; 32],
        executable_bytes: u64,
        canonical_image_path: std::path::PathBuf,
    ) -> Self {
        Self {
            runtime_epoch,
            process_id,
            creation_time_filetime_100ns,
            executable_sha256,
            executable_bytes,
            canonical_image_path,
        }
    }

    pub fn runtime_epoch(&self) -> u64 {
        self.runtime_epoch
    }

    pub fn process_id(&self) -> u32 {
        self.process_id
    }

    pub fn creation_time_filetime_100ns(&self) -> u64 {
        self.creation_time_filetime_100ns
    }

    pub fn executable_sha256(&self) -> [u8; 32] {
        self.executable_sha256
    }

    pub fn executable_bytes(&self) -> u64 {
        self.executable_bytes
    }

    pub fn canonical_image_path(&self) -> &std::path::Path {
        &self.canonical_image_path
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_only(
        runtime_epoch: u64,
        process_id: u32,
        creation_time_filetime_100ns: u64,
        executable_sha256: [u8; 32],
        executable_bytes: u64,
        canonical_image_path: std::path::PathBuf,
    ) -> Self {
        Self::new(
            runtime_epoch,
            process_id,
            creation_time_filetime_100ns,
            executable_sha256,
            executable_bytes,
            canonical_image_path,
        )
    }
}

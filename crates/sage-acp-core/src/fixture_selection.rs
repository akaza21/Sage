use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
};

pub const PROFILE_MARKER_NAME: &str = ".sage-disposable-profile-v1";

pub const PROFILE_MARKER_BYTES: &[u8] = b"sage-disposable-profile-v1\n";

#[derive(Debug, Clone)]
pub struct FixtureSelection {
    pub proof_root: PathBuf,
    pub profile_root: PathBuf,
    pub durable_dir: PathBuf,
    pub project_root: PathBuf,
    pub artifact_path: PathBuf,
    pub artifact_sha256: [u8; 32],
    pub artifact_bytes: u64,
    pub case: String,
}

impl FixtureSelection {
    pub fn launch_metadata(
        &self,
        binding_digest: [u8; 32],
        harness_args: Vec<std::ffi::OsString>,
    ) -> Result<
        (
            uuid::Uuid,
            crate::process::ArtifactExpectation,
            crate::process::BoundedOsArgs,
        ),
        crate::adapter::AdapterRuntimeError,
    > {
        use crate::{
            adapter::AdapterRuntimeError,
            process::{ArtifactExpectation, BoundedOsArgs},
        };
        let identity = |digest: [u8; 32]| {
            let mut bytes = [0; 16];
            bytes.copy_from_slice(&digest[..16]);
            uuid::Uuid::from_bytes(bytes)
        };
        let artifact = ArtifactExpectation::new(
            identity(self.artifact_sha256),
            self.artifact_path.clone(),
            self.artifact_sha256,
            self.artifact_bytes,
        )
        .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let mut args = vec![
            "--case".into(),
            self.case.clone().into(),
            "--seed".into(),
            "0".into(),
        ];
        args.extend(harness_args);
        let fixed_args =
            BoundedOsArgs::new(args).map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        Ok((identity(binding_digest), artifact, fixed_args))
    }

    pub fn revalidate(&self) -> io::Result<()> {
        require_plain_directory(&self.proof_root)?;
        if !self.profile_root.starts_with(&self.proof_root) || self.profile_root == self.proof_root
        {
            return Err(invalid_profile());
        }
        let mut suffix = self.proof_root.clone();
        for component in self
            .profile_root
            .strip_prefix(&self.proof_root)
            .map_err(|_| invalid_profile())?
            .components()
        {
            suffix.push(component);
            require_plain_directory(&suffix)?;
        }
        require_plain_directory(&self.profile_root)?;
        require_marker(&self.profile_root)?;
        require_plain_directory(&self.durable_dir)?;
        require_plain_directory(&self.project_root)?;
        if self.durable_dir.parent() != Some(self.profile_root.as_path())
            || overlaps(&self.project_root, &self.profile_root)
        {
            return Err(invalid_profile());
        }
        verify_fixture_artifact(
            &self.artifact_path,
            self.artifact_sha256,
            self.artifact_bytes,
        )
    }

    #[cfg(feature = "fixture")]
    pub fn consume_one_shot(&self) -> io::Result<()> {
        self.revalidate()?;
        claim_launch(
            &self.durable_dir,
            sage_acp_protocol::native_cases::native_case_spans_restart(&self.case),
        )
    }
}

const LAUNCH_RECEIPTS: [(&str, &[u8]); 2] = [
    (
        "codex-fixture-launch-once-v1",
        b"sage:cp14:codex-fixture-launch-once:v1\n",
    ),
    (
        "fixture-relaunch-once-v1",
        b"sage:fixture-relaunch-once:v1\n",
    ),
];

pub fn claim_launch(durable_dir: &Path, spans_restart: bool) -> io::Result<()> {
    use std::io::Write;

    let allowed = if spans_restart { 2 } else { 1 };
    for (name, body) in &LAUNCH_RECEIPTS[..allowed] {
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(durable_dir.join(name))
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        file.write_all(body)?;
        return file.sync_all();
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

pub fn verify_fixture_artifact(path: &Path, sha256: [u8; 32], bytes: u64) -> io::Result<()> {
    use sha2::{Digest, Sha256};

    if !is_local_absolute(path) || path.extension() != Some(OsStr::new("exe")) {
        return Err(invalid_profile());
    }
    let mut prefix = PathBuf::new();
    for component in path.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(invalid_profile());
        }
        prefix.push(component);
        if prefix.is_dir() {
            require_plain_directory(&prefix)?;
        }
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || is_reparse(&metadata) || metadata.len() != bytes {
        return Err(invalid_profile());
    }
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut chunk = [0_u8; 64 * 1024];
    let mut observed_bytes = 0_u64;
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        observed_bytes = observed_bytes
            .checked_add(read as u64)
            .ok_or_else(invalid_profile)?;
        if observed_bytes > bytes {
            return Err(invalid_profile());
        }
        digest.update(&chunk[..read]);
    }
    if observed_bytes != bytes || <[u8; 32]>::from(digest.finalize()) != sha256 {
        return Err(invalid_profile());
    }
    Ok(())
}

pub fn invalid_profile() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "disposable profile is invalid")
}

pub fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

#[cfg(windows)]
pub fn is_local_absolute(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) && path.is_absolute()
}

#[cfg(not(windows))]
pub fn is_local_absolute(path: &Path) -> bool {
    path.is_absolute()
}

pub fn require_marker(root: &Path) -> io::Result<()> {
    let marker = root.join(PROFILE_MARKER_NAME);
    let file = open_marker(&marker)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file()
        || is_reparse(&metadata)
        || metadata.len() != PROFILE_MARKER_BYTES.len() as u64
    {
        return Err(invalid_profile());
    }
    let mut bytes = Vec::with_capacity(PROFILE_MARKER_BYTES.len() + 1);
    file.take(PROFILE_MARKER_BYTES.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes != PROFILE_MARKER_BYTES {
        return Err(invalid_profile());
    }
    Ok(())
}

#[cfg(windows)]
fn open_marker(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(windows))]
fn open_marker(path: &Path) -> io::Result<File> {
    File::open(path)
}

pub fn require_plain_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() || is_reparse(&metadata) {
        return Err(invalid_profile());
    }
    Ok(())
}

#[cfg(windows)]
pub fn is_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

pub type CodexFixtureSelection = FixtureSelection;

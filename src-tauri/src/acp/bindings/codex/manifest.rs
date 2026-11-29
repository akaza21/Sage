#[cfg(feature = "codex-provisioning-helper")]
use std::path::{Path, PathBuf};

pub(crate) fn known_commands() -> &'static crate::acp::command_placement::KnownCommandTable {
    static TABLE: std::sync::OnceLock<crate::acp::command_placement::KnownCommandTable> =
        std::sync::OnceLock::new();
    crate::acp::command_placement::KnownCommandTable::load(
        &TABLE,
        include_bytes!("known_commands.json"),
    )
}

#[cfg(feature = "codex-provisioning-helper")]
use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
use sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY;
use sage_acp_protocol::pinned_schema_sha256;
#[cfg(feature = "codex-provisioning-helper")]
use sage_acp_protocol::{pinned_codex_version, pinned_schema_prefix};
use serde::Deserialize;

#[cfg(feature = "codex-provisioning-helper")]
const MANIFEST_BYTES: usize = 64 * 1024;
#[cfg(feature = "codex-provisioning-helper")]
const ARTIFACTS_MAX: usize = 64;
#[cfg(feature = "codex-provisioning-helper")]
const ARTIFACT_BYTES_MAX: u64 = 1024 * 1024 * 1024;
#[cfg(feature = "codex-provisioning-helper")]
const PATH_BYTES_MAX: usize = 32 * 1024;
/// Source commit of the pinned release, from the package's SLSA provenance.
#[cfg(feature = "codex-provisioning-helper")]
pub(super) const PINNED_CODEX_COMMIT: &str = "086ccc833bc9cf01024ad2dd6af7dbd421b6bf9a";
#[cfg(feature = "codex-provisioning-helper")]
const PINNED_PACKAGE_NAME: &str = "@openai/codex";
#[cfg(feature = "codex-provisioning-helper")]
pub(super) const PINNED_PACKAGE_VERSION: &str = concat!(pinned_codex_version!(), "-win32-x64");
#[cfg(feature = "codex-provisioning-helper")]
const PINNED_PACKAGE_SHA1: &str = "d79951fa28f9fd34c245c84723e2eb547c9acf73";
#[cfg(feature = "codex-provisioning-helper")]
const PINNED_PACKAGE_INTEGRITY: &str = "sha512-duPCBwflc8qhQdLekbL8fDYF646tW4gj0/l9BDnsVhEzoqm6OwxMAJXDFwSOLUUJPCmjBeM+eHYAx4fP/hwfjg==";
#[cfg(feature = "codex-provisioning-helper")]
const PINNED_PACKAGE_PACKED_BYTES: u64 = 181_015_521;
#[cfg(feature = "codex-provisioning-helper")]
pub(super) const PINNED_PACKAGE_UNPACKED_BYTES: u64 = 501_483_647;
pub(crate) const PINNED_SCHEMA_SHA256: &str = pinned_schema_sha256!();
#[cfg(feature = "codex-provisioning-helper")]
const PINNED_CODEX_HOME_SUFFIX: &str = concat!(
    r"CodexState\codex-app-server-",
    pinned_codex_version!(),
    "-",
    pinned_schema_prefix!()
);

#[cfg(feature = "codex-provisioning-helper")]
mod pinned_artifacts;

#[cfg(feature = "codex-provisioning-helper")]
pub(super) use pinned_artifacts::PINNED_ARTIFACT_COUNT;
#[cfg(feature = "codex-provisioning-helper")]
use pinned_artifacts::{ExpectedArtifact, PINNED_ARTIFACTS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Platform {
    WindowsX86_64,
    LinuxX86_64,
    MacosAarch64,
    MacosX86_64,
}

#[cfg(test)]
impl Platform {
    pub(crate) const fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::WindowsX86_64
        }
        #[cfg(target_os = "linux")]
        {
            Self::LinuxX86_64
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Self::MacosAarch64
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            Self::MacosX86_64
        }
    }
}

#[cfg(feature = "codex-provisioning-helper")]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Artifact {
    pub path: PathBuf,
    pub sha256: String,
    pub byte_len: u64,
}

#[cfg(feature = "codex-provisioning-helper")]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CuratedPacketMetadata {
    pub schema_version: u8,
    pub binding_id: String,
    pub platform: Platform,
    pub codex_source_commit: String,
    pub codex_runtime_version: String,
    pub package_name: String,
    pub package_version: String,
    pub package_tarball_sha1: String,
    pub package_integrity_sha512: String,
    pub package_packed_byte_len: u64,
    pub package_unpacked_byte_len: u64,
    pub app_server_schema_sha256: String,
    pub entrypoint: Artifact,
    pub supporting_artifacts: Vec<Artifact>,
    pub codex_home: PathBuf,
    pub state_policy: StatePolicy,
    pub transport: Transport,
    pub workspace_policy: WorkspacePolicy,
    pub capability_ceiling: CuratedCapabilityCeiling,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CuratedCapabilityCeiling {
    pub protocol_identity: String,
    pub new_session: bool,
    pub resume_session: bool,
    pub load_session: bool,
    pub close_session: bool,
    pub prompt: bool,
    pub cancel: bool,
    pub model_list: bool,
    pub child_conversation_projection: bool,
    pub collaboration_event_projection: bool,
}

#[cfg(feature = "codex-provisioning-helper")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StatePolicy {
    IsolatedBindingDirectory,
}

#[cfg(feature = "codex-provisioning-helper")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Transport {
    StdioJsonl,
}

#[cfg(feature = "codex-provisioning-helper")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspacePolicy {
    SingleRootOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// This type has not inspected the physical files. In particular, it does not
/// prove canonical paths, file hashes, signatures, reparse-point safety, ACLs,
/// immutability, or launch-time identity.
#[cfg(feature = "codex-provisioning-helper")]
pub(crate) struct MetadataValidatedPacket(CuratedPacketMetadata);

#[cfg(feature = "codex-provisioning-helper")]
impl MetadataValidatedPacket {
    pub(crate) fn metadata(&self) -> &CuratedPacketMetadata {
        &self.0
    }

    pub(crate) fn codex_home(&self) -> &Path {
        &self.0.codex_home
    }

    pub(super) fn managed_package_root(&self) -> PathBuf {
        let mut root = self.0.entrypoint.path.clone();
        for _ in Path::new(PINNED_ARTIFACTS[0].relative_path).components() {
            let removed = root.pop();
            debug_assert!(removed, "validated entrypoint has the pinned suffix");
        }
        root
    }

    pub(super) fn physical_artifact_claims(
        &self,
    ) -> impl Iterator<Item = (&Artifact, &'static str)> {
        std::iter::once((&self.0.entrypoint, PINNED_ARTIFACTS[0].relative_path)).chain(
            self.0
                .supporting_artifacts
                .iter()
                .zip(PINNED_ARTIFACTS.iter().skip(1))
                .map(|(artifact, expected)| (artifact, expected.relative_path)),
        )
    }
}

/// The pinned package's Windows relative paths, entrypoint first.
#[cfg(all(test, feature = "codex-provisioning-helper"))]
pub(super) fn pinned_artifact_paths() -> impl Iterator<Item = &'static str> {
    PINNED_ARTIFACTS
        .iter()
        .map(|artifact| artifact.relative_path)
}

#[cfg(feature = "codex-provisioning-helper")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum PacketMetadataError {
    #[error("packet metadata exceeds its byte limit")]
    ManifestBytes,
    #[error("packet metadata is malformed or has an unknown field")]
    Malformed,
    #[error("packet metadata identity is invalid")]
    Identity,
    #[error("packet artifact metadata is invalid")]
    Artifact,
}

#[cfg(feature = "codex-provisioning-helper")]
pub(crate) fn parse_packet_metadata(
    bytes: &[u8],
) -> Result<MetadataValidatedPacket, PacketMetadataError> {
    if bytes.len() > MANIFEST_BYTES {
        return Err(PacketMetadataError::ManifestBytes);
    }
    let metadata: CuratedPacketMetadata =
        serde_json::from_slice(bytes).map_err(|_| PacketMetadataError::Malformed)?;
    validate_packet_metadata(&metadata)?;
    Ok(MetadataValidatedPacket(metadata))
}

#[cfg(feature = "codex-provisioning-helper")]
fn validate_packet_metadata(metadata: &CuratedPacketMetadata) -> Result<(), PacketMetadataError> {
    if metadata.schema_version != 1
        || metadata.binding_id != "codex-app-server"
        || metadata.platform != Platform::WindowsX86_64
        || metadata.codex_source_commit != PINNED_CODEX_COMMIT
        || metadata.codex_runtime_version != PINNED_CODEX_VERSION
        || metadata.package_name != PINNED_PACKAGE_NAME
        || metadata.package_version != PINNED_PACKAGE_VERSION
        || metadata.package_tarball_sha1 != PINNED_PACKAGE_SHA1
        || metadata.package_integrity_sha512 != PINNED_PACKAGE_INTEGRITY
        || metadata.package_packed_byte_len != PINNED_PACKAGE_PACKED_BYTES
        || metadata.package_unpacked_byte_len != PINNED_PACKAGE_UNPACKED_BYTES
        || metadata.app_server_schema_sha256 != PINNED_SCHEMA_SHA256
        || metadata.supporting_artifacts.len() != PINNED_ARTIFACTS.len() - 1
        || metadata.supporting_artifacts.len() > ARTIFACTS_MAX - 1
        || metadata.capability_ceiling != pinned_capability_ceiling()
    {
        return Err(PacketMetadataError::Identity);
    }

    let mut total = validate_artifact(&metadata.entrypoint, metadata.platform)?;
    let package_root = validate_expected_artifact(&metadata.entrypoint, PINNED_ARTIFACTS[0])?;
    let mut paths = vec![normalized_path_key(
        &metadata.entrypoint.path,
        metadata.platform,
    )];
    for (artifact, expected) in metadata
        .supporting_artifacts
        .iter()
        .zip(PINNED_ARTIFACTS.iter().skip(1))
    {
        total = total
            .checked_add(validate_artifact(artifact, metadata.platform)?)
            .ok_or(PacketMetadataError::Artifact)?;
        if validate_expected_artifact(artifact, *expected)? != package_root {
            return Err(PacketMetadataError::Artifact);
        }
        let key = normalized_path_key(&artifact.path, metadata.platform);
        if paths.iter().any(|existing| existing == &key) {
            return Err(PacketMetadataError::Artifact);
        }
        paths.push(key);
    }
    if total > ARTIFACT_BYTES_MAX || total != metadata.package_unpacked_byte_len {
        return Err(PacketMetadataError::Artifact);
    }
    validate_codex_home(&metadata.codex_home, &package_root)?;
    Ok(())
}

pub(super) fn pinned_capability_ceiling() -> CuratedCapabilityCeiling {
    CuratedCapabilityCeiling {
        protocol_identity: PINNED_PROTOCOL_IDENTITY.into(),
        new_session: true,
        resume_session: true,
        load_session: true,
        close_session: true,
        prompt: true,
        cancel: true,
        model_list: true,
        child_conversation_projection: true,
        collaboration_event_projection: true,
    }
}

#[cfg(feature = "codex-provisioning-helper")]
fn validate_expected_artifact(
    artifact: &Artifact,
    expected: ExpectedArtifact,
) -> Result<String, PacketMetadataError> {
    if artifact.sha256 != expected.sha256 || artifact.byte_len != expected.byte_len {
        return Err(PacketMetadataError::Artifact);
    }
    let value = normalized_path_key(&artifact.path, Platform::WindowsX86_64);
    let suffix = format!(r"\{}", expected.relative_path.to_ascii_lowercase());
    let root_len = value
        .len()
        .checked_sub(suffix.len())
        .filter(|_| value.ends_with(&suffix))
        .ok_or(PacketMetadataError::Artifact)?;
    let root = value[..root_len].to_owned();
    if root.is_empty() || root.ends_with('\\') {
        return Err(PacketMetadataError::Artifact);
    }
    Ok(root)
}

#[cfg(feature = "codex-provisioning-helper")]
fn validate_codex_home(path: &Path, package_root: &str) -> Result<(), PacketMetadataError> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.is_empty()
        || raw.len() > PATH_BYTES_MAX
        || !absolute_normalized(path, Platform::WindowsX86_64)
    {
        return Err(PacketMetadataError::Artifact);
    }
    let home = normalized_path_key(path, Platform::WindowsX86_64);
    if !home.ends_with(&format!(
        r"\{}",
        PINNED_CODEX_HOME_SUFFIX.to_ascii_lowercase()
    )) || same_or_descendant(&home, package_root)
        || same_or_descendant(package_root, &home)
    {
        return Err(PacketMetadataError::Artifact);
    }
    Ok(())
}

#[cfg(feature = "codex-provisioning-helper")]
fn same_or_descendant(path: &str, parent: &str) -> bool {
    path == parent || path.starts_with(&format!(r"{parent}\"))
}

#[cfg(feature = "codex-provisioning-helper")]
fn validate_artifact(artifact: &Artifact, platform: Platform) -> Result<u64, PacketMetadataError> {
    let path = artifact.path.as_os_str().to_string_lossy();
    if path.is_empty()
        || path.len() > PATH_BYTES_MAX
        || artifact.byte_len == 0
        || artifact.byte_len > ARTIFACT_BYTES_MAX
        || !valid_hex(&artifact.sha256, 64)
        || !absolute_normalized(&artifact.path, platform)
    {
        return Err(PacketMetadataError::Artifact);
    }
    Ok(artifact.byte_len)
}

#[cfg(feature = "codex-provisioning-helper")]
fn absolute_normalized(path: &Path, platform: Platform) -> bool {
    let raw = path.as_os_str().to_string_lossy();
    match platform {
        Platform::WindowsX86_64 => {
            let bytes = raw.as_bytes();
            bytes.len() >= 4
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
                && !raw.contains('/')
                && !raw.split('\\').enumerate().any(|(index, part)| {
                    part.is_empty()
                        || matches!(part, "." | "..")
                        || (index == 0 && part.len() != 2)
                        || (index > 0
                            && (part.contains(':') || part.ends_with('.') || part.ends_with(' ')))
                })
        }
        Platform::LinuxX86_64 | Platform::MacosAarch64 | Platform::MacosX86_64 => {
            raw.starts_with('/')
                && !raw
                    .split('/')
                    .skip(1)
                    .any(|part| part.is_empty() || matches!(part, "." | ".."))
        }
    }
}

#[cfg(feature = "codex-provisioning-helper")]
fn normalized_path_key(path: &Path, platform: Platform) -> String {
    let value = path.as_os_str().to_string_lossy().into_owned();
    match platform {
        Platform::WindowsX86_64 => value.to_ascii_lowercase(),
        Platform::LinuxX86_64 | Platform::MacosAarch64 | Platform::MacosX86_64 => value,
    }
}

#[cfg(feature = "codex-provisioning-helper")]
fn valid_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

pub(crate) fn terminal_metadata() -> &'static crate::acp::command_placement::TerminalMetadata {
    static METADATA: std::sync::OnceLock<crate::acp::command_placement::TerminalMetadata> =
        std::sync::OnceLock::new();
    crate::acp::command_placement::TerminalMetadata::load(
        &METADATA,
        include_bytes!("terminal.json"),
        known_commands(),
    )
}

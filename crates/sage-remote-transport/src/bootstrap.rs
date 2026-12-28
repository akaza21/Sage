//! Remote `sage-host` probe-first bootstrap and SHA-256 tamper-verified install.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use sage_host_protocol::frame::{HelperInTheWay, PROTOCOL_VERSION};
use sage_host_protocol::id::{RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{BootstrapStage, HostConnectError};
use sha2::{Digest, Sha256};

use crate::TransportError;
use crate::bootstrap_windows::{reported_error, windows_install_script, windows_probe_script};

pub const MAX_HOST_BINARY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseChecksum {
    pub target: &'static str,
    pub sha256_hex: &'static str,
    pub download_url: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteProbeResult {
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub in_the_way: Option<HelperInTheWay>,
    pub installed_version_matches: bool,
    pub installed_sha256: String,
    pub binary_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrappedBinary {
    pub remote_path: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub used_existing: bool,
}

pub struct LocalHelper {
    pub path: PathBuf,
    pub sha256_hex: String,
}

impl LocalHelper {
    async fn read(self) -> Result<Vec<u8>, TransportError> {
        tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(&self.path)?;
            verify_sha256(&bytes, &self.sha256_hex)?;
            Ok(bytes)
        })
        .await
        .map_err(|_| TransportError::Closed)?
    }
}

pub type RemoteExecFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, TransportError>> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteShell {
    Posix,
    PowerShell,
}

pub trait RemoteBootstrapExecutor: Send + Sync {
    fn exec_script<'a>(
        &'a self,
        shell: RemoteShell,
        script: &'a str,
    ) -> RemoteExecFuture<'a, String>;
    fn upload_and_install<'a>(
        &'a self,
        shell: RemoteShell,
        script: &'a str,
        payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()>;
}

pub fn validate_version_token(version: &str) -> Result<(), TransportError> {
    if version.is_empty()
        || version.len() > 64
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(TransportError::Bootstrap {
            stage: BootstrapStage::CheckingBinary,
            detail: "invalid sage-host version token".into(),
        });
    }
    Ok(())
}

pub fn validate_sha256_hex(hex: &str) -> Result<[u8; 32], HostConnectError> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HostConnectError::BinaryVerifyFailed);
    }
    let mut out = [0_u8; 32];
    for (idx, chunk) in hex.as_bytes().chunks_exact(2).enumerate() {
        let s = std::str::from_utf8(chunk).map_err(|_| HostConnectError::BinaryVerifyFailed)?;
        out[idx] = u8::from_str_radix(s, 16).map_err(|_| HostConnectError::BinaryVerifyFailed)?;
    }
    Ok(out)
}

pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<(), HostConnectError> {
    if bytes.is_empty() || bytes.len() > MAX_HOST_BINARY_BYTES {
        return Err(HostConnectError::BinaryVerifyFailed);
    }
    let expected = validate_sha256_hex(expected_hex)?;
    let actual: [u8; 32] = Sha256::digest(bytes).into();
    let mut diff = 0_u8;
    for (&lhs, &rhs) in actual.iter().zip(expected.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    if std::hint::black_box(diff) != 0 {
        return Err(HostConnectError::BinaryVerifyFailed);
    }
    Ok(())
}

pub fn remote_probe_script(version: &str) -> Result<String, TransportError> {
    validate_version_token(version)?;
    Ok(format!(
        "uname -s; uname -m; \
         BIN=\"$HOME/.sage/bin/sage-host-{version}\"; \
         echo \"BIN=$BIN\"; \
         if [ -x \"$BIN\" ]; then \
           VER=$(\"$BIN\" --version 2>/dev/null || true); \
           echo \"VER=$VER\"; \
           echo \"SUM=$( (sha256sum \"$BIN\" || shasum -a 256 \"$BIN\") 2>/dev/null | awk '{{print $1}}')\"; \
           \"$BIN\" --make-way </dev/null >/dev/null 2>&1; echo \"WAY=$?\"; \
         else \
           echo \"VER=\"; \
         fi"
    ))
}

pub fn parse_remote_probe(
    stdout: &str,
    expected_version: &str,
) -> Result<RemoteProbeResult, TransportError> {
    let mut lines = stdout.trim_start().lines().map(str::trim);
    let os_raw = lines.next().unwrap_or("");
    let arch_raw = lines.next().unwrap_or("");
    let os = match os_raw {
        "Linux" => RemoteOsKind::Linux,
        "Darwin" => RemoteOsKind::MacOs,
        s if s.starts_with("MINGW")
            || s.starts_with("MSYS")
            || s.starts_with("CYGWIN")
            || s == "Windows_NT" =>
        {
            RemoteOsKind::Windows
        }
        other => {
            return Err(TransportError::Bootstrap {
                stage: BootstrapStage::CheckingBinary,
                detail: format!("unsupported remote OS: {other}"),
            });
        }
    };
    let arch = match arch_raw {
        "x86_64" | "amd64" | "AMD64" => RemoteArch::X86_64,
        "aarch64" | "arm64" | "ARM64" => RemoteArch::Aarch64,
        other => {
            return Err(TransportError::Bootstrap {
                stage: BootstrapStage::CheckingBinary,
                detail: format!("unsupported remote arch: {other}"),
            });
        }
    };
    let mut in_the_way = None;
    let mut binary_path = format!("$HOME/.sage/bin/sage-host-{expected_version}");
    let mut found_version = String::new();
    let mut installed_sha256 = String::new();
    for line in lines {
        if let Some(code) = line.strip_prefix("WAY=") {
            in_the_way = code.parse().ok().and_then(HelperInTheWay::from_exit_code);
        } else if let Some(b) = line.strip_prefix("BIN=") {
            binary_path = b.to_owned();
        } else if let Some(v) = line.strip_prefix("VER=") {
            found_version = v.to_owned();
        } else if let Some(sum) = line.strip_prefix("SUM=") {
            installed_sha256 = sum.to_owned();
        }
    }
    let installed_version_matches = found_version == host_version_line(expected_version);
    Ok(RemoteProbeResult {
        os,
        arch,
        in_the_way,
        installed_version_matches,
        installed_sha256,
        binary_path,
    })
}

pub fn host_version_line(version: &str) -> String {
    format!("sage-host {version} (protocol {PROTOCOL_VERSION})")
}

const REPLACE_WHEN_IDLE: &str = "BIN=\"$HOME/.sage/bin/sage-host-$V\"; \
     if [ -x \"$BIN\" ]; then NEW=--new-build; else NEW=; fi; \
     \"$TMP\" --make-way $NEW </dev/null >/dev/null; \
     mv -f \"$TMP\" \"$BIN\"";

pub fn remote_download_install_script(
    version: &str,
    checksum: &ReleaseChecksum,
) -> Result<String, TransportError> {
    validate_version_token(version)?;
    validate_sha256_hex(checksum.sha256_hex).map_err(TransportError::Connect)?;
    if !checksum.download_url.starts_with("https://")
        || checksum
            .download_url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\'' || c == '"')
    {
        return Err(TransportError::InsecureSchemeRefused);
    }
    let hex = checksum.sha256_hex.to_ascii_lowercase();
    let url = checksum.download_url;
    Ok(format!(
        "set -eu; mkdir -p \"$HOME/.sage/bin\"; \
         TMP=\"$HOME/.sage/bin/.sage-host.tmp.$$\"; \
         cleanup() {{ rm -f \"$TMP\"; }}; trap cleanup EXIT; \
         umask 077; \
         if command -v curl >/dev/null 2>&1; then curl -fsSL '{url}' -o \"$TMP\"; \
         elif command -v wget >/dev/null 2>&1; then wget -qO \"$TMP\" '{url}'; \
         else exit 12; fi; \
         GOT=$( (sha256sum \"$TMP\" 2>/dev/null || shasum -a 256 \"$TMP\") | awk '{{print $1}}' | tr 'A-F' 'a-f' ); \
         if [ \"$GOT\" != '{hex}' ]; then rm -f \"$TMP\"; exit 42; fi; \
         chmod 0755 \"$TMP\"; \
         V='{version}'; {REPLACE_WHEN_IDLE}"
    ))
}

pub fn remote_stdin_install_script(
    version: &str,
    expected_sha256_hex: &str,
) -> Result<String, TransportError> {
    validate_version_token(version)?;
    validate_sha256_hex(expected_sha256_hex).map_err(TransportError::Connect)?;
    let hex = expected_sha256_hex.to_ascii_lowercase();
    Ok(format!(
        "set -eu; mkdir -p \"$HOME/.sage/bin\"; \
         TMP=\"$HOME/.sage/bin/.sage-host.tmp.$$\"; \
         cleanup() {{ rm -f \"$TMP\"; }}; trap cleanup EXIT; \
         umask 077; cat > \"$TMP\"; \
         GOT=$( (sha256sum \"$TMP\" 2>/dev/null || shasum -a 256 \"$TMP\") | awk '{{print $1}}' | tr 'A-F' 'a-f' ); \
         if [ \"$GOT\" != '{hex}' ]; then rm -f \"$TMP\"; exit 42; fi; \
         chmod 0755 \"$TMP\"; \
         V='{version}'; {REPLACE_WHEN_IDLE}"
    ))
}

pub async fn ensure_remote_binary<E, F>(
    executor: &E,
    version: &str,
    checksum: Option<&ReleaseChecksum>,
    resolve_local: F,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<BootstrappedBinary, TransportError>
where
    E: RemoteBootstrapExecutor,
    F: FnOnce(RemoteOsKind, RemoteArch) -> Result<LocalHelper, String> + Send + 'static,
{
    on_stage(BootstrapStage::CheckingBinary);
    let probe = probe_remote(executor, version).await?;
    let (os, arch) = (probe.os, probe.arch);
    let binary = |used_existing| BootstrappedBinary {
        remote_path: probe.binary_path.clone(),
        os,
        arch,
        used_existing,
    };

    if !probe.installed_version_matches
        && os != RemoteOsKind::Windows
        && let Some(release) = checksum
    {
        on_stage(BootstrapStage::DownloadingBinary);
        let dl_script = remote_download_install_script(version, release)?;
        match executor.exec_script(RemoteShell::Posix, &dl_script).await {
            Ok(_) => return Ok(binary(false)),
            Err(
                err @ (TransportError::Connect(HostConnectError::BinaryVerifyFailed)
                | TransportError::HelperInTheWay(_)),
            ) => return Err(err),
            Err(_) => {}
        }
    }

    let local = tokio::task::spawn_blocking(move || resolve_local(os, arch))
        .await
        .map_err(|_| TransportError::Closed)?;

    if probe.installed_version_matches {
        if let Some(in_the_way) = probe.in_the_way {
            return Err(in_the_way.into());
        }
        let other_build = local.ok().filter(|helper| {
            !probe.installed_sha256.is_empty() && helper.sha256_hex != probe.installed_sha256
        });
        if let Some(helper) = other_build {
            match upload(executor, os, version, helper, on_stage).await {
                Ok(()) => return Ok(binary(false)),
                Err(err) if !leaves_helper_usable(&err) => return Err(err),
                Err(_) => {}
            }
        }
        return Ok(binary(true));
    }

    let refused = |detail| TransportError::Bootstrap {
        stage: BootstrapStage::UploadingBinary,
        detail,
    };
    let helper = local.map_err(refused)?;
    upload(executor, os, version, helper, on_stage).await?;
    Ok(binary(false))
}

async fn upload<E: RemoteBootstrapExecutor>(
    executor: &E,
    os: RemoteOsKind,
    version: &str,
    helper: LocalHelper,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<(), TransportError> {
    on_stage(BootstrapStage::UploadingBinary);
    let (shell, script) = if os == RemoteOsKind::Windows {
        let script = windows_install_script(version, &helper.sha256_hex)?;
        (RemoteShell::PowerShell, script)
    } else {
        let script = remote_stdin_install_script(version, &helper.sha256_hex)?;
        (RemoteShell::Posix, script)
    };
    let bytes = helper.read().await?;
    match executor.upload_and_install(shell, &script, &bytes).await {
        Err(TransportError::Bootstrap { stage, detail }) => Err(TransportError::Bootstrap {
            stage,
            detail: reported_error(&detail).unwrap_or(&detail).to_owned(),
        }),
        other => other,
    }
}

async fn probe_remote<E: RemoteBootstrapExecutor>(
    executor: &E,
    version: &str,
) -> Result<RemoteProbeResult, TransportError> {
    let script = remote_probe_script(version)?;
    let answer = executor.exec_script(RemoteShell::Posix, &script).await;
    let not_posix = match answer.and_then(|stdout| parse_remote_probe(&stdout, version)) {
        Ok(probe) if probe.os != RemoteOsKind::Windows => return Ok(probe),
        Ok(_) => None,
        Err(err @ TransportError::Bootstrap { .. }) => Some(err),
        Err(err) => return Err(err),
    };
    let script = windows_probe_script(version)?;
    let answer = executor.exec_script(RemoteShell::PowerShell, &script).await;
    match answer.and_then(|stdout| parse_remote_probe(&stdout, version)) {
        Err(TransportError::Bootstrap { stage, detail }) => {
            let reported = reported_error(&detail).map(str::to_owned);
            match (reported, not_posix) {
                (None, Some(not_posix)) => Err(not_posix),
                (reported, _) => Err(TransportError::Bootstrap {
                    stage,
                    detail: reported.unwrap_or(detail),
                }),
            }
        }
        other => other,
    }
}

fn leaves_helper_usable(err: &TransportError) -> bool {
    matches!(
        err,
        TransportError::Bootstrap { .. }
            | TransportError::Timeout
            | TransportError::Io(_)
            | TransportError::Connect(HostConnectError::BinaryVerifyFailed)
            | TransportError::HelperInTheWay(HelperInTheWay::InUse)
    )
}

pub fn os_slug(os: RemoteOsKind) -> &'static str {
    match os {
        RemoteOsKind::Linux => "linux",
        RemoteOsKind::MacOs => "macos",
        RemoteOsKind::Windows => "windows",
    }
}

pub fn arch_slug(arch: RemoteArch) -> &'static str {
    match arch {
        RemoteArch::X86_64 => "x86_64",
        RemoteArch::Aarch64 => "aarch64",
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

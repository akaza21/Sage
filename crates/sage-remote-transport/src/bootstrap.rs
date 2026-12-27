//! Remote `sage-host` probe-first bootstrap and SHA-256 tamper-verified install.

use std::future::Future;
use std::pin::Pin;

use sage_host_protocol::id::{RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{BootstrapStage, HostConnectError};
use sha2::{Digest, Sha256};

use crate::TransportError;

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
    pub has_live_sock: bool,
    pub installed_version_matches: bool,
    pub binary_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrappedBinary {
    pub remote_path: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub used_existing: bool,
}

pub type RemoteExecFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, TransportError>> + Send + 'a>>;

pub trait RemoteBootstrapExecutor: Send + Sync {
    fn exec_script<'a>(&'a self, script: &'a str) -> RemoteExecFuture<'a, String>;
    fn upload_and_install<'a>(
        &'a self,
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
           if [ -S \"$HOME/.sage/run/host.sock\" ] && \"$BIN\" --status >/dev/null 2>&1; then \
             echo SOCK=1; \
           else \
             echo SOCK=0; \
           fi; \
         else \
           echo \"VER=\"; echo SOCK=0; \
         fi"
    ))
}

pub fn parse_remote_probe(
    stdout: &str,
    expected_version: &str,
) -> Result<RemoteProbeResult, TransportError> {
    let mut lines = stdout.lines().map(str::trim);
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
    let mut has_live_sock = false;
    let mut binary_path = format!("$HOME/.sage/bin/sage-host-{expected_version}");
    let mut found_version = String::new();
    for line in lines {
        if line == "SOCK=1" {
            has_live_sock = true;
        } else if let Some(b) = line.strip_prefix("BIN=") {
            binary_path = b.to_owned();
        } else if let Some(v) = line.strip_prefix("VER=") {
            found_version = v.to_owned();
        }
    }
    let installed_version_matches = !found_version.is_empty()
        && found_version
            .split_whitespace()
            .any(|tok| tok == expected_version || tok.strip_prefix('v') == Some(expected_version));
    Ok(RemoteProbeResult {
        os,
        arch,
        has_live_sock,
        installed_version_matches,
        binary_path,
    })
}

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
         mv -f \"$TMP\" \"$HOME/.sage/bin/sage-host-{version}\""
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
         mv -f \"$TMP\" \"$HOME/.sage/bin/sage-host-{version}\""
    ))
}

pub async fn ensure_remote_binary_with_provider<E, F>(
    executor: &E,
    version: &str,
    checksum: Option<&ReleaseChecksum>,
    resolve_local: F,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<BootstrappedBinary, TransportError>
where
    E: RemoteBootstrapExecutor,
    F: FnOnce(RemoteOsKind, RemoteArch) -> Result<Option<(Vec<u8>, String)>, String>,
{
    on_stage(BootstrapStage::CheckingBinary);
    let probe_script = remote_probe_script(version)?;
    let probe_out = executor.exec_script(&probe_script).await?;
    let probe = parse_remote_probe(&probe_out, version)?;

    if probe.installed_version_matches {
        return Ok(BootstrappedBinary {
            remote_path: probe.binary_path,
            os: probe.os,
            arch: probe.arch,
            used_existing: true,
        });
    }

    if let Some(release) = checksum {
        on_stage(BootstrapStage::DownloadingBinary);
        let dl_script = remote_download_install_script(version, release)?;
        match executor.exec_script(&dl_script).await {
            Ok(_) => {
                return Ok(BootstrappedBinary {
                    remote_path: probe.binary_path,
                    os: probe.os,
                    arch: probe.arch,
                    used_existing: false,
                });
            }
            Err(err @ TransportError::Connect(HostConnectError::BinaryVerifyFailed)) => {
                return Err(err);
            }
            Err(_) => {}
        }
    }

    match resolve_local(probe.os, probe.arch) {
        Ok(Some((bytes, expected_hex))) => {
            on_stage(BootstrapStage::UploadingBinary);
            verify_sha256(&bytes, &expected_hex)?;
            let upload_script = remote_stdin_install_script(version, &expected_hex)?;
            executor.upload_and_install(&upload_script, &bytes).await?;
            return Ok(BootstrappedBinary {
                remote_path: probe.binary_path,
                os: probe.os,
                arch: probe.arch,
                used_existing: false,
            });
        }
        Err(detail) => {
            return Err(TransportError::Bootstrap {
                stage: BootstrapStage::UploadingBinary,
                detail,
            });
        }
        Ok(None) => {}
    }

    Err(TransportError::Bootstrap {
        stage: BootstrapStage::UploadingBinary,
        detail: format!(
            "sage-host {version} is not installed on the remote host and no matching local binary was found for {:?}/{:?}. Install sage-host-{version} under ~/.sage/bin/ on the remote host or place sage-host-{}-{} in your local Sage profile remote-bins folder.",
            probe.os,
            probe.arch,
            os_slug(probe.os),
            arch_slug(probe.arch),
        ),
    })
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

pub async fn ensure_remote_binary<E: RemoteBootstrapExecutor>(
    executor: &E,
    version: &str,
    checksum: Option<&ReleaseChecksum>,
    local_binary: Option<(&[u8], &str)>,
    on_stage: &mut (dyn FnMut(BootstrapStage) + Send),
) -> Result<BootstrappedBinary, TransportError> {
    let local = local_binary.map(|(b, h)| (b.to_vec(), h.to_owned()));
    match ensure_remote_binary_with_provider(
        executor,
        version,
        checksum,
        |_, _| Ok(local),
        on_stage,
    )
    .await
    {
        Err(TransportError::Bootstrap {
            stage: BootstrapStage::UploadingBinary,
            ..
        }) => Err(TransportError::Connect(
            HostConnectError::BinaryVerifyFailed,
        )),
        other => other,
    }
}

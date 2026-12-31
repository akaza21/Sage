//! Checks and POSIX install script builders for remote `sage-host` bootstrap.

use sage_host_protocol::frame::PROTOCOL_VERSION;
use sage_host_protocol::id::{RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{BootstrapStage, HostConnectError};
use sha2::{Digest, Sha256};

use crate::TransportError;

pub const MAX_HOST_BINARY_BYTES: usize = 64 * 1024 * 1024;

const REPLACE_WHEN_IDLE: &str = "BIN=\"$HOME/.sage/bin/sage-host-$V\"; \
     if [ -x \"$BIN\" ]; then NEW=--new-build; else NEW=; fi; \
     \"$TMP\" --make-way $NEW </dev/null >/dev/null; \
     mv -f \"$TMP\" \"$BIN\"";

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

pub fn host_version_line(version: &str) -> String {
    format!("sage-host {version} (protocol {PROTOCOL_VERSION})")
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

pub(crate) fn remote_download_install_script_checked(
    version: &str,
    sha256_hex: &str,
    download_url: &str,
) -> Result<String, TransportError> {
    validate_version_token(version)?;
    validate_sha256_hex(sha256_hex).map_err(TransportError::Connect)?;
    if !download_url.starts_with("https://")
        || download_url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\'' || c == '"')
    {
        return Err(TransportError::InsecureSchemeRefused);
    }
    let hex = sha256_hex.to_ascii_lowercase();
    Ok(format!(
        "set -eu; mkdir -p \"$HOME/.sage/bin\"; \
         TMP=\"$HOME/.sage/bin/.sage-host.tmp.$$\"; \
         cleanup() {{ rm -f \"$TMP\"; }}; trap cleanup EXIT; \
         umask 077; \
         if command -v curl >/dev/null 2>&1; then curl -fsSL '{download_url}' -o \"$TMP\"; \
         elif command -v wget >/dev/null 2>&1; then wget -qO \"$TMP\" '{download_url}'; \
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

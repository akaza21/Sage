//! Checks on the values that go into a bootstrap script, for every shell.

use sage_host_protocol::route::{BootstrapStage, HostConnectError};

use crate::TransportError;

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

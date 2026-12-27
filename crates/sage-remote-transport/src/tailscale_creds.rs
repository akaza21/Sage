//! OS-protected credential store (DPAPI / `0600` file, never plaintext SQLite)
//! and strict `wss://`/`https://` URL enforcement.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{HostConnectError, is_loopback_name};
use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::Zeroizing;

use crate::TransportError;

#[derive(Clone, Default)]
pub struct TlsClientOptions {
    pub custom_roots: Option<Arc<rustls::RootCertStore>>,
    pub connect_addr: Option<SocketAddr>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedHostCredential {
    pub host_id: HostInstanceId,
    pub wss_url: String,
    pub host_name: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_name: Option<String>,
}

#[derive(Clone)]
pub struct CredentialStore {
    dir: PathBuf,
}

impl CredentialStore {
    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn save(&self, cred: &PairedHostCredential) -> Result<(), TransportError> {
        enforce_wss_url(&cred.wss_url)?;
        fs::create_dir_all(&self.dir).map_err(cred_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        let plain = Zeroizing::new(serde_json::to_vec(cred).map_err(cred_err)?);
        let sealed = seal_credential_bytes(&plain)?;
        let path = self.cred_path(cred.host_id);
        let tmp = path.with_extension("tmp");
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(cred_err)?;
        f.write_all(&sealed)
            .and_then(|_| f.flush())
            .map_err(cred_err)?;
        drop(f);
        fs::rename(&tmp, &path).map_err(cred_err)?;
        Ok(())
    }

    pub fn load(
        &self,
        host_id: HostInstanceId,
    ) -> Result<Option<PairedHostCredential>, TransportError> {
        let path = self.cred_path(host_id);
        if !path.exists() {
            return Ok(None);
        }
        let sealed = fs::read(&path).map_err(cred_err)?;
        let plain = Zeroizing::new(unseal_credential_bytes(&sealed)?);
        let cred: PairedHostCredential = serde_json::from_slice(&plain).map_err(cred_err)?;
        enforce_wss_url(&cred.wss_url)?;
        Ok(Some(cred))
    }

    pub fn delete(&self, host_id: HostInstanceId) -> Result<(), TransportError> {
        let path = self.cred_path(host_id);
        if path.exists() {
            fs::remove_file(path).map_err(cred_err)?;
        }
        Ok(())
    }

    fn cred_path(&self, host_id: HostInstanceId) -> PathBuf {
        self.dir.join(format!("{host_id}.cred"))
    }
}

pub fn cred_store_dir(profile_dir: &Path) -> PathBuf {
    profile_dir.join("credentials")
}

pub fn enforce_wss_url(raw: &str) -> Result<Url, TransportError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 || trimmed.chars().any(char::is_control) {
        return Err(TransportError::InvalidUrl {
            reason: "empty or control characters in URL".into(),
        });
    }
    let parsed = Url::parse(trimmed).map_err(|e| TransportError::InvalidUrl {
        reason: e.to_string(),
    })?;
    match parsed.scheme() {
        "wss" | "https" => {}
        "ws" | "http" => return Err(TransportError::InsecureSchemeRefused),
        other => {
            return Err(TransportError::InvalidUrl {
                reason: format!("unsupported scheme '{other}'"),
            });
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(TransportError::InvalidUrl {
            reason: "userinfo is forbidden in remote host URLs".into(),
        });
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| TransportError::InvalidUrl {
            reason: "missing URL host".into(),
        })?;
    if is_loopback_name(host) {
        return Err(TransportError::Connect(HostConnectError::LoopbackRefused));
    }
    Ok(parsed)
}

pub(crate) fn to_https_endpoint(
    wss_url: &str,
    path: &str,
    query: Option<&str>,
) -> Result<Url, TransportError> {
    let mut url = enforce_wss_url(wss_url)?;
    url.set_scheme("https")
        .map_err(|_| TransportError::InsecureSchemeRefused)?;
    url.set_path(path);
    url.set_query(query);
    url.set_fragment(None);
    Ok(url)
}

pub(crate) fn to_wss_endpoint(
    wss_url: &str,
    path: &str,
    ticket: &str,
) -> Result<Url, TransportError> {
    let mut url = enforce_wss_url(wss_url)?;
    url.set_scheme("wss")
        .map_err(|_| TransportError::InsecureSchemeRefused)?;
    url.set_path(path);
    url.set_query(Some(&format!("ticket={ticket}")));
    url.set_fragment(None);
    Ok(url)
}

pub(crate) fn to_wss_base(raw: &str) -> Result<String, TransportError> {
    let mut url = enforce_wss_url(raw)?;
    url.set_scheme("wss")
        .map_err(|_| TransportError::InsecureSchemeRefused)?;
    url.set_path("");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string().trim_end_matches('/').to_owned())
}

fn cred_err(e: impl std::fmt::Display) -> TransportError {
    TransportError::CredentialStore {
        detail: e.to_string(),
    }
}

#[cfg(windows)]
fn seal_credential_bytes(plain: &[u8]) -> Result<Vec<u8>, TransportError> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plain.len()).map_err(|_| cred_err("credential too large"))?,
        pbData: plain.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points to `plain`; output is freed below.
    unsafe {
        CryptProtectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    }
    .map_err(cred_err)?;
    // SAFETY: `output.pbData` holds `output.cbData` valid bytes allocated by DPAPI.
    let protected =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    // SAFETY: `output.pbData` was allocated by `CryptProtectData`.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
    }
    Ok(BASE64.encode(protected).into_bytes())
}

#[cfg(windows)]
fn unseal_credential_bytes(encoded: &[u8]) -> Result<Vec<u8>, TransportError> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    let encrypted = BASE64.decode(encoded).map_err(cred_err)?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(encrypted.len()).map_err(|_| cred_err("credential too large"))?,
        pbData: encrypted.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points to `encrypted`; output is freed below.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    }
    .map_err(cred_err)?;
    // SAFETY: `output.pbData` holds `output.cbData` valid bytes allocated by DPAPI.
    let plain =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    // SAFETY: `output.pbData` was allocated by `CryptUnprotectData`.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
    }
    Ok(plain)
}

#[cfg(not(windows))]
fn seal_credential_bytes(plain: &[u8]) -> Result<Vec<u8>, TransportError> {
    Ok(BASE64.encode(plain).into_bytes())
}

#[cfg(not(windows))]
fn unseal_credential_bytes(encoded: &[u8]) -> Result<Vec<u8>, TransportError> {
    BASE64.decode(encoded).map_err(cred_err)
}

//! Reviewed spawn boundary for opt-in external password manager CLIs (`op`, `bw`, `rbw`).
//!
//! Enforces strict 5s timeout with OS process-tree containment, 2 MiB stdout cap,
//! flag-injection rejection, `CREATE_NO_WINDOW` on Windows, minimal typed JSON parsing,
//! and volatile wiping of raw CLI stdout buffers.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{Ordering, compiler_fence};
use std::time::{Duration, Instant};

use sage_browser::{BwListItem, OpFieldValue, OpListItem, PasswordSecret, RbwRawItem};
#[cfg(windows)]
use sage_process::job::JobBoundary;
use url::Url;

const CLI_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CLI_STDOUT_BYTES: usize = 2 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;
const MAX_ITEM_ID_LEN: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExternalVaultProvider {
    #[default]
    LocalOnly,
    OnePassword,
    Bitwarden,
    Rbw,
}

type ProviderMeta = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
);

impl ExternalVaultProvider {
    pub const ALL: [Self; 4] = [
        Self::LocalOnly,
        Self::OnePassword,
        Self::Bitwarden,
        Self::Rbw,
    ];

    const fn meta(self) -> ProviderMeta {
        match self {
            Self::LocalOnly => ("local", "Sage Local Vault", "Local", None),
            Self::OnePassword => ("op", "1Password CLI (op)", "1Password", Some("op")),
            Self::Bitwarden => ("bw", "Bitwarden CLI (bw)", "Bitwarden", Some("bw")),
            Self::Rbw => ("rbw", "rbw (Bitwarden daemon)", "rbw", Some("rbw")),
        }
    }

    pub const fn id(self) -> &'static str {
        self.meta().0
    }

    pub const fn label(self) -> &'static str {
        self.meta().1
    }

    pub const fn short_badge(self) -> &'static str {
        self.meta().2
    }

    pub const fn binary_name(self) -> Option<&'static str> {
        self.meta().3
    }

    pub(super) fn from_persisted(raw: &str) -> Self {
        match raw.trim() {
            "op" => Self::OnePassword,
            "bw" => Self::Bitwarden,
            "rbw" => Self::Rbw,
            _ => Self::LocalOnly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    LocalVault,
    External(ExternalVaultProvider),
}

impl CredentialSource {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::LocalVault => "Local",
            Self::External(p) => p.short_badge(),
        }
    }
}

/// Summary of one autofillable account for an exact origin (never carries a password).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginCredential {
    pub id: String,
    pub origin: String,
    pub username: String,
    pub source: CredentialSource,
}

/// Extracts `(exact_origin, host)` ONLY for `https://` or loopback `http://localhost`/`127.0.0.1`.
pub fn exact_autofill_origin(page_url: &str) -> Option<(String, String)> {
    let trimmed = page_url.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let ok = match parsed.scheme() {
        "https" => !host.is_empty(),
        "http" => matches!(host.as_str(), "localhost" | "127.0.0.1"),
        _ => false,
    };
    let origin = ok.then(|| parsed.origin().ascii_serialization())?;
    (origin != "null").then_some((origin, host))
}

fn wipe_slice(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: Each reference points to valid initialized memory inside `bytes`.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

struct WipeBytes(Vec<u8>);

impl WipeBytes {
    fn extend_wiped(&mut self, chunk: &[u8]) {
        let needed = self.0.len().saturating_add(chunk.len());
        if needed > self.0.capacity() {
            let cap = needed
                .max(self.0.capacity().saturating_mul(2))
                .min(MAX_CLI_STDOUT_BYTES);
            let mut grown = Vec::with_capacity(cap);
            grown.extend_from_slice(&self.0);
            drop(Self(std::mem::replace(&mut self.0, grown)));
        }
        self.0.extend_from_slice(chunk);
    }
}

impl Drop for WipeBytes {
    fn drop(&mut self) {
        wipe_slice(&mut self.0);
    }
}

fn read_bounded_wiped(mut reader: impl Read) -> WipeBytes {
    let mut out = WipeBytes(Vec::with_capacity(READ_CHUNK_BYTES));
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    while out.0.len() < MAX_CLI_STDOUT_BYTES {
        let limit = (MAX_CLI_STDOUT_BYTES - out.0.len()).min(chunk.len());
        match reader.read(&mut chunk[..limit]) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_wiped(&chunk[..n]);
                wipe_slice(&mut chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    wipe_slice(&mut chunk);
    out
}

pub(super) fn find_binary_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let names = [
        format!("{name}.exe"),
        format!("{name}.cmd"),
        format!("{name}.bat"),
        name.to_owned(),
    ];
    #[cfg(not(windows))]
    let names = [name.to_owned()];
    std::env::split_paths(&path_var)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |file| dir.join(file)))
        .find(|full| full.is_file())
}

struct ChildGuard {
    child: Child,
    #[cfg(windows)]
    job: Option<JobBoundary>,
    reaped: bool,
}

impl ChildGuard {
    fn terminate(&mut self) {
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            let _ = job.terminate();
        }
        #[cfg(unix)]
        if !self.reaped
            && let Ok(pgid) = libc::pid_t::try_from(self.child.id())
            && pgid > 0
        {
            // SAFETY: Child was spawned in its own process group (`process_group(0)`)
            // and has not yet been reaped, so `pgid` belongs exclusively to this tree.
            unsafe { libc::killpg(pgid, libc::SIGKILL) };
        }
        if !self.reaped {
            let _ = (self.child.kill(), self.child.wait());
            self.reaped = true;
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.reaped {
            self.terminate();
        }
    }
}

fn run_cli_bounded(binary: &Path, args: &[&str]) -> Result<WipeBytes, String> {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let child = cmd
        .spawn()
        .map_err(|_| "Failed to launch password manager CLI.".to_owned())?;
    let mut guard = ChildGuard {
        child,
        #[cfg(windows)]
        job: None,
        reaped: false,
    };
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        let job = JobBoundary::create(32)
            .map_err(|_| "Failed to create password manager job boundary.".to_owned())?;
        // SAFETY: `guard.child` is a live owned process handle valid for this call.
        unsafe { job.assign(guard.child.as_raw_handle()) }
            .map_err(|_| "Failed to contain password manager CLI process.".to_owned())?;
        guard.job = Some(job);
    }
    let stdout = guard.child.stdout.take().ok_or("CLI stdout unavailable.")?;
    let reader = std::thread::Builder::new()
        .name("sage-vault-cli".into())
        .spawn(move || read_bounded_wiped(stdout))
        .map_err(|_| "Failed to spawn password manager reader.")?;
    let deadline = Instant::now() + CLI_TIMEOUT;
    let status = loop {
        match guard.child.try_wait() {
            Ok(Some(s)) => {
                guard.reaped = true;
                break s;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            other => {
                guard.terminate();
                let _ = reader.join();
                return Err(if other.is_ok() {
                    "Password manager CLI timed out after 5s."
                } else {
                    "Password manager CLI failed while running."
                }
                .into());
            }
        }
    };
    guard.terminate();
    let out = reader
        .join()
        .map_err(|_| "Password manager CLI reader failed.")?;
    if !status.success() {
        return Err("Password manager CLI failed; ensure your vault is unlocked.".into());
    }
    Ok(out)
}

fn candidate_matches_origin(raw: &str, exact_origin: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("://") {
        return exact_autofill_origin(trimmed).is_some_and(|(o, _)| o == exact_origin);
    }
    if trimmed.starts_with('/') || trimmed.contains(['@', '?', '#']) {
        return false;
    }
    let bare = trimmed.split('/').next().unwrap_or("");
    if bare.is_empty() || bare.contains(':') {
        return false;
    }
    exact_autofill_origin(&format!("https://{bare}")).is_some_and(|(o, _)| o == exact_origin)
}

fn rbw_uris_match_origin(item: &RbwRawItem, exact_origin: &str) -> bool {
    item.has_matching_uri(|uri| candidate_matches_origin(uri, exact_origin))
}

fn require_bw_session() -> Result<(), String> {
    if std::env::var_os("BW_SESSION").is_none_or(|v| v.is_empty()) {
        return Err("Unlock Bitwarden (`BW_SESSION`) to use `bw`.".into());
    }
    Ok(())
}

pub(super) fn list_external_for_origin(
    provider: ExternalVaultProvider,
    binary: &Path,
    exact_origin: &str,
) -> Result<Vec<OriginCredential>, String> {
    let mk = |id: &str, user: &str| OriginCredential {
        id: id.to_owned(),
        origin: exact_origin.to_owned(),
        username: user.to_owned(),
        source: CredentialSource::External(provider),
    };
    match provider {
        ExternalVaultProvider::LocalOnly => Ok(Vec::new()),
        ExternalVaultProvider::Rbw => {
            let out = run_cli_bounded(binary, &["ls", "--fields", "id,name,user"])?;
            Ok(String::from_utf8_lossy(&out.0)
                .lines()
                .filter_map(|line| {
                    let mut c = line.split('\t');
                    let id = c.next()?.trim();
                    let name = c.next().unwrap_or("").trim();
                    let user = c.next().unwrap_or("").trim();
                    (!id.is_empty() && candidate_matches_origin(name, exact_origin))
                        .then(|| mk(id, user))
                })
                .collect())
        }
        ExternalVaultProvider::OnePassword => {
            let args = ["item", "list", "--categories", "Login", "--format", "json"];
            let out = run_cli_bounded(binary, &args)?;
            let list: Vec<OpListItem> =
                serde_json::from_slice(&out.0).map_err(|_| "Could not parse 1Password items.")?;
            Ok(list
                .iter()
                .filter_map(|e| e.matching_account(|h| candidate_matches_origin(h, exact_origin)))
                .map(|(id, user)| mk(id, user))
                .collect())
        }
        ExternalVaultProvider::Bitwarden => {
            require_bw_session()?;
            let out = run_cli_bounded(binary, &["list", "items", "--url", exact_origin])?;
            let list: Vec<BwListItem> =
                serde_json::from_slice(&out.0).map_err(|_| "Could not parse Bitwarden items.")?;
            Ok(list
                .iter()
                .filter_map(|e| e.matching_account(|u| candidate_matches_origin(u, exact_origin)))
                .map(|(id, user)| mk(id, user))
                .collect())
        }
    }
}

pub(super) fn resolve_external_secret(
    provider: ExternalVaultProvider,
    cred: &OriginCredential,
) -> Result<(String, PasswordSecret), String> {
    let id = cred.id.trim();
    if id.is_empty()
        || id.len() > MAX_ITEM_ID_LEN
        || id.starts_with('-')
        || id.chars().any(char::is_control)
    {
        return Err("Invalid external credential identifier.".into());
    }
    let bin_name = provider.binary_name().ok_or("Unsupported provider.")?;
    let binary = find_binary_on_path(bin_name)
        .ok_or_else(|| format!("CLI `{bin_name}` is not installed on PATH."))?;
    match provider {
        ExternalVaultProvider::Rbw => {
            let mismatch = "Selected `rbw` entry does not match this page's exact origin.";
            let (expected_origin, _) = exact_autofill_origin(&cred.origin).ok_or(mismatch)?;
            let out = run_cli_bounded(&binary, &["get", "--raw", id])?;
            let item: RbwRawItem =
                serde_json::from_slice(&out.0).map_err(|_| "Could not read `rbw` entry.")?;
            if !rbw_uris_match_origin(&item, &expected_origin) {
                return Err(mismatch.into());
            }
            item.into_credentials(&cred.username)
                .ok_or_else(|| "Selected `rbw` entry has no password.".into())
        }
        ExternalVaultProvider::OnePassword => {
            let out = run_cli_bounded(
                &binary,
                &[
                    "item",
                    "get",
                    id,
                    "--fields",
                    "label=password",
                    "--reveal",
                    "--format",
                    "json",
                ],
            )?;
            let field: OpFieldValue =
                serde_json::from_slice(&out.0).map_err(|_| "Could not read 1Password entry.")?;
            let pw = field
                .value
                .filter(|s| !s.expose().is_empty())
                .ok_or("Selected 1Password entry has no password.")?;
            Ok((cred.username.clone(), pw))
        }
        ExternalVaultProvider::Bitwarden => {
            require_bw_session()?;
            let out = run_cli_bounded(&binary, &["get", "password", id])?;
            let raw =
                std::str::from_utf8(&out.0).map_err(|_| "Invalid UTF-8 returned by Bitwarden.")?;
            let pw = raw.trim_end_matches(['\r', '\n']);
            if pw.is_empty() {
                return Err("Selected Bitwarden entry has no password.".into());
            }
            Ok((cred.username.clone(), PasswordSecret::new(pw.to_owned())))
        }
        ExternalVaultProvider::LocalOnly => Err("Invalid external provider.".into()),
    }
}

#[cfg(test)]
mod tests {
    use sage_browser::RbwRawItem;

    use super::{candidate_matches_origin, exact_autofill_origin, rbw_uris_match_origin};

    #[test]
    fn exact_autofill_origin_contract() {
        let accepted = [
            ("https://example.com/login", "https://example.com"),
            ("https://example.com:8443/a", "https://example.com:8443"),
            ("http://localhost:3000/app", "http://localhost:3000"),
            ("http://127.0.0.1:5173", "http://127.0.0.1:5173"),
        ];
        for (input, expected) in accepted {
            let got = exact_autofill_origin(input).map(|(o, _)| o);
            assert_eq!(got.as_deref(), Some(expected), "must accept {input}");
        }
        let oversized = format!("https://example.com/{}", "a".repeat(4100));
        for rejected in [
            "http://example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "",
            oversized.as_str(),
        ] {
            assert_eq!(
                exact_autofill_origin(rejected),
                None,
                "must reject {rejected}"
            );
        }
    }

    #[test]
    fn candidate_matches_origin_contract() {
        let cases = [
            ("https://example.com/login", "https://example.com", true),
            ("https://www.example.com", "https://example.com", false),
            ("www.example.com", "https://example.com", false),
            ("example.com", "https://www.example.com", false),
            ("localhost", "http://localhost:3000", false),
            ("localhost:3000", "http://localhost:3000", false),
            ("example.com", "https://example.com", true),
            ("example.com/login", "https://example.com", true),
            ("example.com", "https://example.com:8443", false),
            ("example.com", "http://example.com", false),
        ];
        for (candidate, origin, expected) in cases {
            assert_eq!(
                candidate_matches_origin(candidate, origin),
                expected,
                "candidate={candidate:?} origin={origin:?}"
            );
        }
    }

    #[test]
    fn rbw_uris_match_origin_contract() {
        let cases = [
            (
                r#"{"data":{"password":"p","uris":[{"uri":"https://example.com/login"}]}}"#,
                "https://example.com",
                true,
            ),
            (
                r#"{"data":{"password":"p","uris":[{"uri":"https://www.example.com/login"}]}}"#,
                "https://example.com",
                false,
            ),
            (
                r#"{"data":{"password":"p","uris":[{"uri":"https://evil.com"}]}}"#,
                "https://example.com",
                false,
            ),
            (
                r#"{"data":{"password":"p","uris":[]}}"#,
                "https://example.com",
                false,
            ),
            (r#"{"data":{"password":"p"}}"#, "https://example.com", false),
            (
                r#"{"uris":["https://example.com/app"],"password":"p"}"#,
                "https://example.com",
                true,
            ),
        ];
        for (raw_json, origin, expected) in cases {
            let item: RbwRawItem = serde_json::from_str(raw_json).expect("valid rbw json");
            assert_eq!(
                rbw_uris_match_origin(&item, origin),
                expected,
                "json={raw_json} origin={origin}"
            );
        }
    }
}

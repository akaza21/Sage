//! The one place Sage starts `gh`: created suspended and contained like Git
//! (a kill-on-close Job Object on Windows, its own process group on Unix),
//! an environment allowlist, a hard timeout and bounded stdout/stderr.
//! Token values are read only to be redacted from captured output.

use std::{
    collections::hash_map::DefaultHasher,
    ffi::OsString,
    hash::{Hash, Hasher},
    io::Read as _,
    path::PathBuf,
    process::Stdio,
    time::{Duration, UNIX_EPOCH},
};

use sage_git::gh_program::find_gh;
use sage_process::process_tree::ProcessTree;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::classify::{ForgeError, bounded, redact};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_STDOUT_BYTES: usize = 256 * 1024;
const MAX_STDERR_BYTES: usize = 4 * 1024;
const MAX_HOSTS_FILE_BYTES: u64 = 64 * 1024;
/// Variables `gh` may see. `GH_HOST` is left out: Sage passes `--hostname`.
const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "PATHEXT",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "GH_CONFIG_DIR",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "SystemRoot",
    "SystemDrive",
    "TEMP",
    "TMP",
    "TMPDIR",
];
const TOKEN_VARS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// How `gh` is started. Tests point `program` at a `gh`-shaped executable.
#[derive(Debug, Clone)]
pub struct GhConfig {
    pub program: PathBuf,
    /// Overrides for allowlisted variables only; anything else is ignored.
    pub env_overrides: Vec<(String, OsString)>,
    pub timeout: Duration,
}

impl Default for GhConfig {
    fn default() -> Self {
        Self {
            program: PathBuf::from("gh"),
            env_overrides: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// A finished `gh` run. `stderr` is already redacted and bounded.
pub(crate) struct GhOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr: String,
}

impl GhConfig {
    fn environment(&self) -> Vec<(String, OsString)> {
        let mut env: Vec<(String, OsString)> = ENV_ALLOWLIST
            .iter()
            .filter_map(|name| std::env::var_os(name).map(|value| ((*name).to_owned(), value)))
            .collect();
        for (name, value) in &self.env_overrides {
            if ENV_ALLOWLIST.contains(&name.as_str()) {
                env.retain(|(existing, _)| existing != name);
                env.push((name.clone(), value.clone()));
            }
        }
        env
    }

    /// Returns a non-secret discriminant hash of the active `gh` account identity
    /// for `host` (effective token env var, config directory, and bounded
    /// `hosts.yml` digest). Never stores, logs, or returns any raw token.
    pub fn account_identity_fingerprint(&self, host: &str) -> u64 {
        let env = self.environment();
        let var = |name: &str| {
            env.iter()
                .find(|(existing, _)| existing == name)
                .map(|(_, value)| value.as_os_str())
        };
        let normalized_host = host.to_ascii_lowercase();
        let mut hasher = DefaultHasher::new();
        normalized_host.hash(&mut hasher);
        self.program.hash(&mut hasher);

        let token_vars: &[&str] = if normalized_host == super::url::GITHUB_HOST {
            &["GH_TOKEN", "GITHUB_TOKEN"]
        } else {
            &[
                "GH_ENTERPRISE_TOKEN",
                "GITHUB_ENTERPRISE_TOKEN",
                "GH_TOKEN",
                "GITHUB_TOKEN",
            ]
        };
        for name in token_vars {
            name.hash(&mut hasher);
            if let Some(value) = var(name) {
                1_u8.hash(&mut hasher);
                value.hash(&mut hasher);
            } else {
                0_u8.hash(&mut hasher);
            }
        }

        let config_dir = resolve_gh_config_dir(&var);
        config_dir.hash(&mut hasher);
        if let Some(dir) = config_dir {
            hash_hosts_file(&mut hasher, &dir.join("hosts.yml"));
        }
        hasher.finish()
    }
}

fn resolve_gh_config_dir<'a>(
    var: &impl Fn(&str) -> Option<&'a std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = var("GH_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(xdg) = var("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("gh"));
    }
    if cfg!(windows)
        && let Some(appdata) = var("APPDATA").filter(|v| !v.is_empty())
    {
        return Some(PathBuf::from(appdata).join("GitHub CLI"));
    }
    var("HOME")
        .or_else(|| var("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config").join("gh"))
}

fn hash_hosts_file(hasher: &mut DefaultHasher, path: &std::path::Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        0_u8.hash(hasher);
        return;
    };
    if !meta.is_file() {
        0_u8.hash(hasher);
        return;
    }
    1_u8.hash(hasher);
    meta.len().hash(hasher);
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .hash(hasher);
    if meta.len() <= MAX_HOSTS_FILE_BYTES
        && let Ok(file) = std::fs::File::open(path)
    {
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        if file
            .take(MAX_HOSTS_FILE_BYTES)
            .read_to_end(&mut bytes)
            .is_ok()
        {
            bytes.hash(hasher);
        }
    }
}

/// Runs `gh <args>` once. Arguments are passed as argv, never through a shell.
pub(crate) async fn run_gh(config: &GhConfig, args: &[OsString]) -> Result<GhOutput, ForgeError> {
    let env = config.environment();
    let secrets: Vec<String> = env
        .iter()
        .filter(|(name, _)| TOKEN_VARS.contains(&name.as_str()))
        .filter_map(|(_, value)| value.to_str().map(str::to_owned))
        .collect();
    let variable = |name: &str| {
        let found = env.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_os_str())
    };
    let program = find_gh(&config.program, variable("PATH"), variable("HOME"));
    let mut command = tokio::process::Command::new(&program);
    command
        .args(args)
        // Outside any repository, so `gh` never reads a checkout's config.
        .current_dir(std::env::temp_dir())
        .env_clear()
        .envs(env)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env("CLICOLOR", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match sage_process::spawn::spawn_suspended_tokio(&mut command) {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ForgeError::GhMissing);
        }
        Err(_) => return Err(ForgeError::Unknown("gh could not be started".into())),
    };
    let tree = match ProcessTree::contain(&child) {
        Ok(tree) => tree,
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(ForgeError::Unknown("gh could not be contained".into()));
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let finished = tokio::time::timeout(config.timeout, async {
        let (out, err, status) = tokio::join!(
            read_capped(stdout, MAX_STDOUT_BYTES),
            read_capped(stderr, MAX_STDERR_BYTES),
            child.wait()
        );
        (out, err, status)
    })
    .await;
    let Ok(((stdout, stdout_truncated), (stderr, _), status)) = finished else {
        if child.id().is_none() {
            tree.mark_root_reaped();
        }
        tree.terminate();
        let _ = child.start_kill();
        let _ = child.wait().await;
        return Err(ForgeError::Timeout);
    };
    tree.close();
    let stderr = redact(&String::from_utf8_lossy(&stderr), &secrets);
    Ok(GhOutput {
        success: status.is_ok_and(|s| s.success()),
        stdout,
        stdout_truncated,
        stderr: bounded_lines(&stderr),
    })
}

/// Reads at most `cap` bytes and drains the rest so the child never blocks on a full pipe.
/// Returns the kept bytes and whether any bytes beyond `cap` were dropped.
async fn read_capped(reader: Option<impl AsyncRead + Unpin>, cap: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = reader else {
        return (Vec::new(), false);
    };
    let mut kept = Vec::with_capacity(cap.min(16 * 1024));
    let mut truncated = false;
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => return (kept, truncated),
            Ok(read) => {
                let room = cap.saturating_sub(kept.len());
                if read > room {
                    truncated = true;
                }
                kept.extend_from_slice(&chunk[..read.min(room)]);
            }
        }
    }
}

/// Keeps every line (for classification) but bounds each one.
fn bounded_lines(text: &str) -> String {
    text.lines().map(bounded).collect::<Vec<_>>().join("\n")
}

//! The one place Sage starts `gh`: created suspended and contained like Git
//! (a kill-on-close Job Object on Windows, its own process group on Unix),
//! an environment allowlist, a hard timeout and bounded stdout/stderr.
//! Token values are read only to be redacted from captured output.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use sage_process::process_tree::ProcessTree;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::classify::{ForgeError, bounded, redact};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_STDOUT_BYTES: usize = 256 * 1024;
const MAX_STDERR_BYTES: usize = 4 * 1024;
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
}

/// Ordered macOS/Unix fallback directories for locating `gh` from minimal `.app` `PATH`.
pub fn macos_gh_fallback_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = ["/opt/homebrew/bin", "/usr/local/bin"]
        .map(PathBuf::from)
        .to_vec();
    if let Some(h) = home.filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(h.join(".local/bin"));
    }
    dirs.push(PathBuf::from("/opt/local/bin"));
    dirs
}

/// Resolves bare `"gh"` from `path_var`, then `fallback_dirs`; explicit paths pass through.
pub fn resolve_gh_program_with_fallbacks(
    program: &Path,
    path_var: Option<&OsStr>,
    fallback_dirs: &[PathBuf],
    is_file: impl Fn(&Path) -> bool,
) -> PathBuf {
    if program != Path::new("gh") {
        return program.to_path_buf();
    }
    path_var
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|d| {
            !d.as_os_str().is_empty() && (d.is_absolute() || d.to_string_lossy().starts_with('/'))
        })
        .chain(fallback_dirs.iter().cloned())
        .map(|dir| dir.join("gh"))
        .find(|candidate| is_file(candidate))
        .unwrap_or_else(|| program.to_path_buf())
}

/// Runs `gh <args>` once. Arguments are passed as argv, never through a shell.
pub(crate) async fn run_gh(config: &GhConfig, args: &[OsString]) -> Result<GhOutput, ForgeError> {
    let env = config.environment();
    let secrets: Vec<String> = env
        .iter()
        .filter(|(name, _)| TOKEN_VARS.contains(&name.as_str()))
        .filter_map(|(_, value)| value.to_str().map(str::to_owned))
        .collect();
    #[cfg(unix)]
    let program = resolve_gh_program_with_fallbacks(
        &config.program,
        env.iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.as_os_str()),
        &macos_gh_fallback_dirs(
            env.iter()
                .find(|(k, _)| k == "HOME")
                .map(|(_, v)| Path::new(v)),
        ),
        Path::is_file,
    );
    #[cfg(not(unix))]
    let program = config.program.clone();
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

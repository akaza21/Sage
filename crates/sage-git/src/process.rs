use std::{
    path::Path,
    process::{ExitStatus, Stdio},
    sync::Arc,
};

use sage_core::error::{AppError, AppResult};
use tokio::{process::Command, time::timeout};

use crate::budget;

mod cancellation;
#[cfg(any(test, feature = "test-support"))]
mod command_counts;
#[cfg(any(test, feature = "test-support"))]
pub use command_counts::GitCommandCounts;
mod containment;
pub(crate) mod credential_helpers;
mod execution;
mod parallel_limits;
mod policy;
mod readers;
mod repository_config;
mod root_authority;
mod submodule_isolation;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
use execution::run_admitted;
use readers::{ReaderTasks, read_bounded};
use sage_process::process_tree::{GitChild, ProcessTree};

pub use cancellation::wait_for_cleanup;
pub use containment::abandon_cleanup_on_exit;
pub use policy::GitProcessPolicy;
#[cfg(any(test, feature = "test-support"))]
pub use repository_config::trust_for_test as trust_repository_config_for_test;
pub(crate) use root_authority::GitRootAuthority;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{
    DeadlineWaitGateHandle, GitContainmentTestObservation, GitProcessTestHarness,
    GitReaperTestHandle,
};

const INHERITED_ENV: &[&str] = &[
    "SSH_AUTH_SOCK",
    #[cfg(windows)]
    "SystemRoot",
];

pub struct GitOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub(crate) credential_discovery_failure: Option<&'static str>,
}

struct BoundedBytes {
    bytes: Vec<u8>,
    truncated: bool,
}

struct PostSpawnFailure {
    message: String,
    reaped: bool,
}

pub(crate) async fn run(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    policy: GitProcessPolicy,
) -> AppResult<GitOutput> {
    run_inner(root, args, stdout_limit, policy, None).await
}

pub async fn run_cancellable(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    input: Option<Vec<u8>>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
) -> AppResult<GitOutput> {
    let mut policy = GitProcessPolicy::read(budget::READ);
    policy.stdin = input;
    cancellation::CANCELLED
        .scope(cancelled, run(root, args, stdout_limit, policy))
        .await
}

pub(crate) async fn run_with_authority(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    policy: GitProcessPolicy,
    root_authority: GitRootAuthority,
) -> AppResult<GitOutput> {
    run_inner(root, args, stdout_limit, policy, Some(root_authority)).await
}

async fn run_inner(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    policy: GitProcessPolicy,
    root_authority: Option<GitRootAuthority>,
) -> AppResult<GitOutput> {
    cancellation::ensure_active()?;
    let repository = repository_config::admit(root, root_authority.as_ref()).await?;
    if repository.is_some()
        && root_authority
            .as_ref()
            .is_some_and(|authority| !authority.anchors_repository())
    {
        return Err(AppError::InvalidRequest(
            "workspace root changed before Git access".into(),
        ));
    }
    run_admitted(
        root,
        args,
        stdout_limit,
        policy,
        root_authority,
        repository.as_ref(),
    )
    .await
}

#[cfg(any(test, feature = "test-support"))]
pub fn fixture_git() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(name);
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    command
}

const PATHNAME_COMMANDS: &[&str] = &["check-ignore"];

fn configured_command(
    root: &Path,
    args: &[&str],
    root_authority: Option<&GitRootAuthority>,
    repository: Option<&repository_config::AdmittedRepository>,
    remote_helpers: Option<&[&'static str]>,
) -> Command {
    let mut command = Command::new("git");
    if args.first() != Some(&"update-index") {
        command.arg("--no-optional-locks");
    }
    if !args
        .first()
        .is_some_and(|name| PATHNAME_COMMANDS.contains(name))
    {
        command.arg("--literal-pathspecs");
    }
    command
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(["-c", "core.fsmonitor=false"])
        .args(["-c", "core.attributesFile=/dev/null"])
        .args(["-c", "core.excludesFile=/dev/null"])
        .args(["-c", "maintenance.auto=false"])
        .args(["-c", "gc.auto=0"])
        .args(["-c", "safe.bareRepository=explicit"]);
    for setting in submodule_isolation::CONFIG {
        command.arg("-c").arg(setting);
    }
    for setting in repository
        .into_iter()
        .flat_map(repository_config::AdmittedRepository::parallel_overrides)
    {
        command.arg("-c").arg(setting);
    }
    if let Some(helpers) = remote_helpers
        && !helpers.is_empty()
    {
        command.args(["-c", "credential.helper="]);
        for h in helpers {
            command.args(["-c", &format!("credential.helper={h}")]);
        }
    }
    if let Some(root_authority) = root_authority {
        root_authority.bind_child(&mut command, root);
    } else {
        command.arg("-C").arg(repository_config::os_path(root));
    }
    command
        .args(submodule_isolation::arguments(args))
        .env_clear()
        .env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .envs(
            INHERITED_ENV
                .iter()
                .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(helpers) = remote_helpers {
        command
            .env("GCM_INTERACTIVE", "never")
            .env("GCM_GUI_PROMPT", "false");
        if !helpers.is_empty() {
            command.envs(credential_helpers::env_pairs(
                credential_helpers::REMOTE_ENV,
            ));
        }
    }
    if let Some(repository) = repository {
        command
            .env("GIT_DIR", repository.git_dir())
            .env("GIT_WORK_TREE", repository.work_tree());
    }
    command
}

async fn read_host_config_scope(scope: &str) -> Result<Vec<u8>, &'static str> {
    let mut cmd = Command::new("git");
    cmd.args(["config", scope, "--list", "--no-includes", "-z"])
        .env_clear()
        .envs([("GIT_TERMINAL_PROMPT", "0"), ("LC_ALL", "C")])
        .envs(credential_helpers::env_pairs(credential_helpers::HOST_ENV))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let _ = Some(std::env::temp_dir())
        .filter(|p| p.is_dir())
        .map(|p| cmd.current_dir(p));
    let mut child = sage_process::spawn::spawn_suspended_tokio(&mut cmd).map_err(|_| "spawn")?;
    let Ok(tree) = ProcessTree::contain(&child) else {
        let _ = child.start_kill();
        return Err("spawn");
    };
    let done = if let Some((o, e)) = child.stdout.take().zip(child.stderr.take()) {
        let mut r = ReaderTasks {
            stdout: Some(tokio::spawn(read_bounded(o, 64 * 1024))),
            stderr: Some(tokio::spawn(read_bounded(e, 4 * 1024))),
            failed: false,
        };
        let fut = async {
            let st = child.wait().await.ok()?;
            Some((
                st,
                r.stdout.take()?.await.ok()?.ok()?,
                r.stderr.take()?.await.ok()?.ok()?,
            ))
        };
        timeout(budget::READ, fut)
            .await
            .map_err(|_| "timeout")
            .and_then(|v| v.ok_or("spawn"))
    } else {
        Err("spawn")
    };
    if done.is_err() {
        let _ = (tree.terminate(), child.start_kill());
    }
    tree.close();
    let (st, out, err) = done?;
    if out.truncated {
        return Err("truncated");
    }
    let missing = String::from_utf8_lossy(&err.bytes).contains("No such file or directory");
    if st.success() || missing {
        return Ok(if st.success() { out.bytes } else { Vec::new() });
    }
    let no_home = credential_helpers::env_pairs(credential_helpers::HOME_ENV).is_empty();
    if scope == "--global" && no_home {
        return Err("missing_home");
    }
    Err("config_error")
}

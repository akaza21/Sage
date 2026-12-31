use std::{
    ffi::{OsStr, OsString},
    path::Path,
    process::{ExitStatus, Stdio},
    sync::{Arc, OnceLock},
    time::Instant,
};

use sage_core::error::{AppError, AppResult, GitCredentialHelperFailure};
use tokio::{process::Command, time::timeout};

use crate::{budget, status_cache::INDEX_REFRESH};

mod cancellation;
#[cfg(any(test, feature = "test-support"))]
mod command_counts;
#[cfg(any(test, feature = "test-support"))]
pub use command_counts::GitCommandCounts;
mod containment;
pub(crate) mod credential_helpers;
mod execution;
mod line_endings;
mod parallel_limits;
pub(crate) mod persons_config;
mod policy;
mod readers;
mod repository_config;
mod root_authority;
mod submodule_isolation;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod turns;
use execution::run_admitted;
pub(crate) use policy::CloneProgress;
use readers::{ReaderTasks, read_bounded};
use sage_process::process_tree::{GitChild, ProcessTree};

pub use cancellation::wait_for_cleanup;
pub use containment::abandon_cleanup_on_exit;
pub use policy::GitProcessPolicy;
#[cfg(any(test, feature = "test-support"))]
pub use repository_config::trust_for_test as trust_repository_config_for_test;
pub(crate) use repository_config::{AdmittedBoundary, exact_boundary as exact_repository_boundary};
pub(crate) use root_authority::GitRootAuthority;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{GitContainmentTestObservation, GitProcessTestHarness, GitReaperTestHandle};
#[doc(hidden)]
pub use turns::subscribe_lock_waiters;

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
    pub(crate) credential_discovery_failure: Option<GitCredentialHelperFailure>,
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
    cancellable(cancelled, run(root, args, stdout_limit, policy)).await
}

pub(crate) async fn cancellable<T>(
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    git: impl Future<Output = T>,
) -> T {
    cancellation::CANCELLED.scope(cancelled, git).await
}

/// `folder` was just created and is empty, so there is no repository config to check in it,
/// and Git may not look for one above it.
pub(crate) async fn run_in_new_folder(
    folder: &Path,
    args: &[&str],
    stdout_limit: usize,
    progress: CloneProgress,
) -> AppResult<GitOutput> {
    let policy = GitProcessPolicy::clone_into_new_folder(progress);
    run_admitted(folder, args, stdout_limit, policy, None, None).await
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
    let fsmonitor_active = repository.as_ref().is_some_and(|r| r.allow_fsmonitor);
    let authority_for_retry = if fsmonitor_active {
        root_authority
            .as_ref()
            .map(GitRootAuthority::try_clone)
            .transpose()?
    } else {
        None
    };
    let policy_for_retry =
        (fsmonitor_active && !policy.mutation && !policy.remote_transport).then(|| policy.clone());
    let result = run_admitted(
        root,
        args,
        stdout_limit,
        policy,
        root_authority,
        repository.as_ref(),
    )
    .await;
    if fsmonitor_active {
        let failed = match &result {
            Ok(output) => !output.status.success(),
            Err(_) => true,
        };
        if failed {
            let updated =
                repository_config::reprobe_fsmonitor(root, authority_for_retry.as_ref()).await;
            if let (Some(updated_repo), Some(retry_policy)) = (updated, policy_for_retry)
                && !updated_repo.allow_fsmonitor
            {
                return run_admitted(
                    root,
                    args,
                    stdout_limit,
                    retry_policy,
                    authority_for_retry,
                    Some(&updated_repo),
                )
                .await;
            }
        }
    }
    result
}

fn git_program() -> &'static OsStr {
    static PROGRAM: OnceLock<OsString> = OnceLock::new();
    PROGRAM.get_or_init(resolve_git_program).as_os_str()
}

fn resolve_git_program() -> OsString {
    #[cfg(windows)]
    {
        if let Some(path_env) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_env) {
                let candidate = dir.join("git.exe");
                if !candidate.is_file() {
                    continue;
                }
                if dir
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("cmd"))
                    && let Some(parent) = dir.parent()
                {
                    for arch in ["mingw64", "clangarm64", "mingw32"] {
                        let real = parent.join(arch).join("bin").join("git.exe");
                        if real.is_file() {
                            return real.into_os_string();
                        }
                    }
                }
                return candidate.into_os_string();
            }
        }
    }
    OsString::from("git")
}

#[cfg(any(test, feature = "test-support"))]
pub fn fixture_git() -> std::process::Command {
    let mut command = std::process::Command::new(git_program());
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

const MAX_HOST_CONFIG_BYTES: usize = 1024 * 1024;
/// `stash` removes the untracked files it saved through a `:/` pathspec of its
/// own, which would match nothing.
const WITHOUT_LITERAL_PATHSPECS: &[&str] = &["check-ignore", "stash"];

fn configured_command(
    root: &Path,
    args: &[&str],
    root_authority: Option<&GitRootAuthority>,
    repository: Option<&repository_config::AdmittedRepository>,
    remote_helpers: Option<&[String]>,
    is_clone: bool,
) -> Command {
    let mut command = Command::new(git_program());
    if args != INDEX_REFRESH {
        command.arg("--no-optional-locks");
    }
    if !args
        .first()
        .is_some_and(|name| WITHOUT_LITERAL_PATHSPECS.contains(name))
    {
        command.arg("--literal-pathspecs");
    }
    const BASE_CFG: &str = "core.hooksPath=/dev/null core.longpaths=true core.attributesFile=/dev/null core.excludesFile=/dev/null maintenance.auto=false gc.auto=0 safe.bareRepository=explicit";
    const BASE_ENV: &str = "GIT_ALLOW_PROTOCOL=file:git:http:https:ssh GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_SYSTEM=/dev/null GIT_NO_LAZY_FETCH=1 GIT_NO_REPLACE_OBJECTS=1 GIT_PAGER=cat GIT_TERMINAL_PROMPT=0 LC_ALL=C";
    for s in BASE_CFG.split(' ').chain(submodule_isolation::CONFIG) {
        command.args(["-c", s]);
    }
    let fsmonitor = if repository.is_some_and(|r| r.allow_fsmonitor) {
        "core.fsmonitor=true"
    } else {
        "core.fsmonitor=false"
    };
    command.args(["-c", fsmonitor]);
    if cfg!(windows) {
        command.args(["-c", "core.fscache=true"]);
    }
    for s in repository
        .into_iter()
        .flat_map(repository_config::AdmittedRepository::config_overrides)
    {
        command.args(["-c", &s]);
    }
    if let Some(helpers) = remote_helpers
        && !helpers.is_empty()
    {
        command.args(["-c", "credential.helper="]);
        for h in helpers {
            command.args(["-c", h]);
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
        .envs(BASE_ENV.split(' ').filter_map(|kv| kv.split_once('=')))
        .envs(
            INHERITED_ENV
                .iter()
                .filter_map(|&n| std::env::var_os(n).map(|v| (n, v))),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if is_clone && let Some(parent) = root.parent() {
        command.env(
            "GIT_CEILING_DIRECTORIES",
            repository_config::os_path(parent),
        );
    }
    if let Some(helpers) = remote_helpers {
        if !is_clone {
            command.envs([("GCM_INTERACTIVE", "never"), ("GCM_GUI_PROMPT", "false")]);
        }
        if !helpers.is_empty() {
            command.envs(credential_helpers::env_pairs(
                credential_helpers::REMOTE_ENV,
            ));
        }
    }
    if let Some(r) = repository {
        command.envs([("GIT_DIR", r.git_dir()), ("GIT_WORK_TREE", r.work_tree())]);
    }
    command
}

async fn read_host_config(
    scope: &[&str],
    repository: Option<(&Path, &repository_config::AdmittedRepository)>,
) -> Result<Vec<u8>, GitCredentialHelperFailure> {
    let err = GitCredentialHelperFailure::DiscoveryFailed;
    let mut cmd = Command::new(git_program());
    if let Some((root, _)) = repository {
        cmd.arg("-C").arg(repository_config::os_path(root));
    }
    cmd.args(["config", "--list", "-z"])
        .args(scope)
        .env_clear()
        .envs([("GIT_TERMINAL_PROMPT", "0"), ("LC_ALL", "C")])
        .envs(credential_helpers::env_pairs(credential_helpers::HOST_ENV))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some((_, repository)) = repository {
        cmd.envs([
            ("GIT_DIR", repository.git_dir()),
            ("GIT_WORK_TREE", repository.work_tree()),
        ]);
    }
    #[cfg(test)]
    let _ = credential_helpers::HOST_CONFIG_FILES.try_with(|files| {
        cmd.env_remove("GIT_CONFIG_NOSYSTEM").envs(files.clone());
    });
    if let Some(p) = Some(std::env::temp_dir()).filter(|p| p.is_dir()) {
        cmd.current_dir(p);
    }
    let mut child = sage_process::spawn::spawn_suspended_tokio(&mut cmd).map_err(|_| err)?;
    let started = Instant::now();
    let Ok(tree) = ProcessTree::contain(&child) else {
        let _ = child.start_kill();
        return Err(err);
    };
    let done = match child.stdout.take().zip(child.stderr.take()) {
        Some((o, e)) => {
            let (ot, et) = (
                tokio::spawn(read_bounded(o, MAX_HOST_CONFIG_BYTES)),
                tokio::spawn(read_bounded(e, 4 * 1024)),
            );
            timeout(budget::READ, async {
                Some((
                    child.wait().await.ok()?,
                    ot.await.ok()?.ok()?,
                    et.await.ok()?.ok()?,
                ))
            })
            .await
            .ok()
            .flatten()
            .ok_or(err)
        }
        None => Err(err),
    };
    if done.is_err() {
        if child.id().is_none() {
            tree.mark_root_reaped();
        }
        let _ = (tree.terminate(), child.start_kill());
    }
    tree.close();
    let shown = [&["config", "--list", "-z"], scope].concat();
    let folder = repository.map_or(Path::new(""), |(root, _)| root);
    crate::command_log::record(folder, &shown, started.elapsed(), true);
    let (st, out, e) = done?;
    if !out.truncated && st.success() {
        Ok(out.bytes)
    } else if !out.truncated
        && String::from_utf8_lossy(&e.bytes).contains("No such file or directory")
    {
        Ok(Vec::new())
    } else {
        Err(err)
    }
}

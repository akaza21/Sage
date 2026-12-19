use std::{path::Path, process::Stdio, sync::Arc};

use sage_core::error::{AppError, AppResult};
use sage_process::process_tree::{GitChild, ProcessTree};
use tokio::{io::AsyncWriteExt, time::timeout};

#[cfg(any(test, feature = "test-support"))]
use super::command_counts;
use super::{
    BoundedBytes, GitOutput, GitProcessPolicy, GitRootAuthority, PostSpawnFailure, cancellation,
    configured_command, containment, credential_helpers,
    readers::{ReaderTask, ReaderTasks, read_bounded},
    repository_config,
};

const MAX_STDERR_BYTES: usize = 64 * 1024;

fn cleanup_policy(policy: GitProcessPolicy) -> containment::CleanupPolicy {
    containment::CleanupPolicy {
        reap_timeout: policy.reap_timeout,
        visible_effect: policy.visible_effect,
        #[cfg(any(test, feature = "test-support"))]
        reaper_control: policy.reaper_control,
    }
}

pub(super) async fn run_admitted(
    root: &Path,
    args: &[&str],
    stdout_limit: usize,
    policy: GitProcessPolicy,
    root_authority: Option<GitRootAuthority>,
    repository: Option<&repository_config::AdmittedRepository>,
) -> AppResult<GitOutput> {
    if let Some(root_authority) = &root_authority {
        root_authority.ensure_names(root)?;
    }
    let remote_helpers = if policy.remote_transport {
        tokio::select! {
            helpers = Box::pin(credential_helpers::discover_host_credential_helpers()) => helpers,
            () = cancellation::cancelled() => return Err(cancellation::error()),
        }
    } else {
        Vec::new()
    };
    #[cfg(any(test, feature = "test-support"))]
    let registry = policy
        .containment_registry
        .clone()
        .unwrap_or_else(containment::git_containment);
    #[cfg(not(any(test, feature = "test-support")))]
    let registry = containment::git_containment();
    if policy.mutation {
        containment::await_mutation_admission(&registry, policy.admission_timeout).await?;
    }
    let reaper_lease = tokio::select! {
        result = containment::reserve_reaper_owner_with_priority(Arc::clone(&registry), policy.admission_timeout, policy.high_priority) => result?,
        () = cancellation::cancelled() => return Err(cancellation::error()),
    };

    cancellation::ensure_active()?;
    let mut command = configured_command(
        root,
        args,
        root_authority.as_ref(),
        repository,
        policy.remote_transport,
        &remote_helpers,
    );
    if policy.stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(trace) = &policy.trace2_event {
        command.env("GIT_TRACE2_EVENT", trace);
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = &policy.before_spawn_hook {
        hook();
    }
    let mut child =
        sage_process::spawn::spawn_suspended_tokio(&mut command).map_err(AppError::Io)?;
    #[cfg(any(test, feature = "test-support"))]
    command_counts::record(root, args);
    let tree = match ProcessTree::contain(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.start_kill();
            return Err(AppError::Io(error));
        }
    };
    #[cfg(any(test, feature = "test-support"))]
    if let (Some(hook), Some(pid)) = (&policy.spawned_hook, child.id()) {
        hook(pid);
    }
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            return containment::cleanup_failure(
                GitChild { root: child, tree },
                ReaderTasks::default(),
                reaper_lease,
                PostSpawnFailure {
                    message: "Git stdout was not captured".into(),
                    reaped: false,
                },
                cleanup_policy(policy),
                registry,
                root_authority,
            )
            .await;
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            return containment::cleanup_failure(
                GitChild { root: child, tree },
                ReaderTasks {
                    stdout: Some(tokio::spawn(read_bounded(stdout, stdout_limit))),
                    stderr: None,
                    ..ReaderTasks::default()
                },
                reaper_lease,
                PostSpawnFailure {
                    message: "Git stderr was not captured".into(),
                    reaped: false,
                },
                cleanup_policy(policy),
                registry,
                root_authority,
            )
            .await;
        }
    };
    let mut readers = ReaderTasks {
        stdout: Some(tokio::spawn(read_bounded(stdout, stdout_limit))),
        stderr: Some(tokio::spawn(read_bounded(stderr, MAX_STDERR_BYTES))),
        ..ReaderTasks::default()
    };
    #[cfg(any(test, feature = "test-support"))]
    if policy.post_spawn_failure {
        return containment::cleanup_failure(
            GitChild { root: child, tree },
            readers,
            reaper_lease,
            PostSpawnFailure {
                message: "injected Git failure after spawn and reader setup".into(),
                reaped: false,
            },
            cleanup_policy(policy),
            registry,
            root_authority,
        )
        .await;
    }
    let completed = tokio::select! {
        result = timeout(policy.command_timeout, async {
            let mut stdin_error = None;
            if let Some(input) = &policy.stdin {
                let mut stdin = child.stdin.take().ok_or_else(|| PostSpawnFailure {
                    message: "Git stdin was not captured".into(), reaped: false,
                })?;
                stdin_error = async {
                    stdin.write_all(input).await?;
                    stdin.flush().await
                }.await.err();
            }
            #[cfg(any(test, feature = "test-support"))]
            if let Some(gate) = &policy.deadline_wait_gate {
                gate.wait().await;
            }
            let status = child.wait().await.map_err(|error| PostSpawnFailure {
                message: format!("Git process wait failed: {error}"),
                reaped: false,
            })?;
            #[cfg(any(test, feature = "test-support"))]
            if policy.post_reap_failure {
                return Err(PostSpawnFailure {
                    message: "injected Git output failure after reap".into(),
                    reaped: true,
                });
            }
            let stdout = await_reader(
                &mut readers.stdout,
                &mut readers.failed,
                "stdout",
                #[cfg(any(test, feature = "test-support"))]
                policy.stdout_reader_failure,
                #[cfg(not(any(test, feature = "test-support")))]
                false,
            )
            .await?;
            let stderr =
                await_reader(&mut readers.stderr, &mut readers.failed, "stderr", false).await?;
            if status.success()
                && let Some(error) = stdin_error
            {
                return Err(PostSpawnFailure {
                    message: format!("Git stdin write failed: {error}"), reaped: true,
                });
            }
            Ok::<GitOutput, PostSpawnFailure>(GitOutput {
                status,
                stdout: stdout.bytes,
                stderr: stderr.bytes,
                stdout_truncated: stdout.truncated,
            })
        }) => result.unwrap_or_else(|_| Err(PostSpawnFailure {
            message: "the post-spawn Git deadline expired".into(), reaped: false,
        })),
        () = cancellation::cancelled() => Err(PostSpawnFailure {
            message: "Git watch window cancelled".into(), reaped: false,
        }),
    };

    match completed {
        Ok(output) => Ok(output),
        Err(failure) => {
            containment::cleanup_failure(
                GitChild { root: child, tree },
                readers,
                reaper_lease,
                failure,
                cleanup_policy(policy),
                registry,
                root_authority,
            )
            .await
        }
    }
}

async fn await_reader(
    slot: &mut Option<ReaderTask>,
    failed: &mut bool,
    stream: &str,
    inject_read_failure: bool,
) -> Result<BoundedBytes, PostSpawnFailure> {
    let result = slot
        .as_mut()
        .expect("reader slots are consumed exactly once")
        .await;
    let _completed = slot.take();
    *failed |= !matches!(&result, Ok(Ok(_)));
    let output = result
        .map_err(|error| PostSpawnFailure {
            message: format!("Git {stream} task failed: {error}"),
            reaped: true,
        })?
        .map_err(|error| PostSpawnFailure {
            message: format!("Git {stream} read failed: {error}"),
            reaped: true,
        })?;
    if inject_read_failure {
        return Err(PostSpawnFailure {
            message: format!("injected Git {stream} read failure after reader completion"),
            reaped: true,
        });
    }
    Ok(output)
}

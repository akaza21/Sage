use std::{path::Path, time::Instant};

use sage_core::error::AppError;
use sage_core::error::AppResult;

use crate::budget;

use super::{
    Admission, AdmittedRepository, Fingerprint, GIT_DIR_NAME, GitOutput, GitProcessPolicy,
    GitRootAuthority, Location, MAX_CONFIG_LIST_BYTES, MAX_LOCATION_BYTES, Refusal, discovery_path,
    into_watched, layout, line_endings, parallel_limits, path_protection_keys,
    path_protection_refusal, refusal_message, transport_refusal_message, watch,
};

pub(super) struct Probe {
    pub(super) admission: Admission,
    /// False when the fingerprints cannot prove the verdict stays valid.
    pub(super) cacheable: bool,
}

impl Probe {
    pub(super) async fn run(root: &Path, authority: Option<&GitRootAuthority>) -> AppResult<Self> {
        #[cfg(test)]
        super::tests::record_probe(root);
        let root_buf = root.to_path_buf();
        let (ancestors, unreadable_before_probe) = tokio::task::spawn_blocking(move || {
            let ancestors = root_buf
                .ancestors()
                .map(|directory| watch(directory.join(GIT_DIR_NAME)))
                .collect::<Vec<_>>();
            let unreadable = has_unreadable_config(&ancestors);
            (ancestors, unreadable)
        })
        .await
        .map_err(|error| AppError::Io(std::io::Error::other(error)))?;
        let location = probe_git(
            root,
            authority,
            None,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
                "--show-toplevel",
            ],
            MAX_LOCATION_BYTES,
        )
        .await?;
        if !location.status.success() {
            let unreadable = unreadable_before_probe
                || tokio::task::spawn_blocking({
                    let ancestors = ancestors.clone();
                    move || has_unreadable_config(&ancestors)
                })
                .await
                .unwrap_or(true);
            if unreadable {
                return Ok(Self::uncached_refusal(into_watched(ancestors), UNREADABLE));
            }
            let cacheable = ancestors
                .iter()
                .all(|(_, fingerprint)| *fingerprint == Fingerprint::Missing);
            return Ok(Self {
                admission: Admission {
                    watched: into_watched(ancestors),
                    refusal: None,
                    repository: None,
                    verified_at: Some(Instant::now()),
                    trusted: false,
                    accounted: 0,
                },
                cacheable,
            });
        }
        let location = Location::parse(&location)?;
        let root_buf = root.to_path_buf();
        let resolved = tokio::task::spawn_blocking(move || {
            let (mut watched, cacheable) = discovery_path(ancestors, &location.git_dir);
            AppResult::Ok(match layout::resolve(&root_buf, &location)? {
                Ok(mut layout) => {
                    watched.append(&mut layout.watched);
                    watched.extend(layout.config_files.drain(..).map(watch));
                    Ok((layout.repository, into_watched(watched), cacheable))
                }
                Err(layout) => Err((layout, into_watched(watched))),
            })
        })
        .await
        .map_err(|error| AppError::Io(std::io::Error::other(error)))??;

        let (mut repository, watched, cacheable) = match resolved {
            Ok(resolved) => resolved,
            Err((layout, watched)) => {
                return Ok(Self {
                    admission: Admission {
                        watched,
                        refusal: Some(Refusal::Layout(layout)),
                        repository: None,
                        verified_at: None,
                        trusted: false,
                        accounted: 0,
                    },
                    cacheable: false,
                });
            }
        };
        let refusal = if watched
            .iter()
            .any(|(_, fingerprint, _)| matches!(fingerprint, Fingerprint::Unreadable(_)))
        {
            return Ok(Self::uncached_refusal(watched, UNREADABLE));
        } else if watched
            .iter()
            .any(|(_, fingerprint, _)| fingerprint.is_unverifiable())
        {
            Some(Refusal::Config(TOO_LARGE.to_owned()))
        } else {
            let listing = probe_git(
                root,
                authority,
                Some(&repository),
                &[
                    "config",
                    "--list",
                    "--show-scope",
                    "--no-includes",
                    "--name-only",
                    "-z",
                ],
                MAX_CONFIG_LIST_BYTES,
            )
            .await?;
            if !listing.status.success() {
                return Ok(Self::uncached_refusal(watched, UNREADABLE));
            }
            if listing.stdout_truncated {
                Some(Refusal::Config(TOO_LARGE.to_owned()))
            } else {
                let repo_listing = strip_command_scope(&listing.stdout);
                let refusal = listed_config_refusal(
                    root,
                    authority,
                    &repository,
                    &repo_listing,
                    refusal_message,
                )
                .await?;
                if refusal.is_none() {
                    repository.transport_refusal = transport_refusal_message(&repo_listing);
                    let has_repo_fsmonitor = has_config_key(&repo_listing, b"core.fsmonitor");
                    let repo_fsmonitor = if has_repo_fsmonitor {
                        probe_repo_fsmonitor(root, authority, &repository).await?
                    } else {
                        false
                    };
                    let (line_endings, global_fsmonitor) = line_endings::overrides(
                        root,
                        &repository,
                        &repo_listing,
                        !has_repo_fsmonitor,
                    )
                    .await;
                    repository.line_endings = line_endings;
                    let wants_fsmonitor = if has_repo_fsmonitor {
                        repo_fsmonitor
                    } else {
                        global_fsmonitor
                    };
                    repository.wants_fsmonitor = wants_fsmonitor;
                    repository.allow_fsmonitor = if wants_fsmonitor && cfg!(windows) {
                        fsmonitor_daemon_listening(root, authority, &repository).await?
                    } else {
                        wants_fsmonitor
                    };
                    repository.parallel = Some(if parallel_limits::lists_any(&repo_listing) {
                        read_parallel_caps(root, authority, &repository).await
                    } else {
                        parallel_limits::ParallelLimits::default()
                    });
                }
                refusal
            }
        };
        Ok(Self {
            admission: Admission {
                watched,
                refusal,
                repository: Some(repository),
                verified_at: Some(Instant::now()),
                trusted: false,
                accounted: 0,
            },
            cacheable,
        })
    }

    fn uncached_refusal(watched: std::sync::Arc<[super::WatchedEntry]>, message: &str) -> Self {
        Self {
            admission: Admission {
                watched,
                refusal: Some(Refusal::Config(message.to_owned())),
                repository: None,
                verified_at: None,
                trusted: false,
                accounted: 0,
            },
            cacheable: false,
        }
    }
}

fn strip_command_scope(scoped_listing: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(scoped_listing.len());
    let mut parts = scoped_listing.split(|byte| *byte == 0);
    while let (Some(scope), Some(key)) = (parts.next(), parts.next()) {
        if scope.is_empty() || key.is_empty() || scope == b"command" {
            continue;
        }
        out.extend_from_slice(key);
        out.push(0);
    }
    out
}

fn has_config_key(listing: &[u8], key: &[u8]) -> bool {
    listing
        .split(|byte| *byte == 0)
        .any(|listed| listed.eq_ignore_ascii_case(key))
}

pub(super) async fn fsmonitor_daemon_listening(
    root: &Path,
    authority: Option<&GitRootAuthority>,
    repository: &AdmittedRepository,
) -> AppResult<bool> {
    let status = probe_git(
        root,
        authority,
        Some(repository),
        &["fsmonitor--daemon", "status"],
        256,
    )
    .await?;
    Ok(status.status.success())
}

async fn probe_repo_fsmonitor(
    root: &Path,
    authority: Option<&GitRootAuthority>,
    repository: &AdmittedRepository,
) -> AppResult<bool> {
    for scope in ["--worktree", "--local"] {
        let value = probe_git(
            root,
            authority,
            Some(repository),
            &[
                "config",
                scope,
                "--no-includes",
                "--type=bool",
                "--get",
                "core.fsmonitor",
            ],
            64,
        )
        .await?;
        if value.status.success() {
            return Ok(!value.stdout_truncated && value.stdout.trim_ascii() == b"true");
        }
    }
    Ok(false)
}

fn has_unreadable_config(ancestors: &[(std::path::PathBuf, Fingerprint)]) -> bool {
    ancestors
        .iter()
        .any(|(entry, fingerprint)| match fingerprint {
            Fingerprint::Unreadable(_) => true,
            Fingerprint::Directory(_) => matches!(
                Fingerprint::of(&entry.join("config")),
                Fingerprint::Unreadable(_)
            ),
            _ => false,
        })
}

const UNREADABLE: &str = "Sage did not run Git here because it could not read this repository's \
     Git config to check it. Use the terminal for Git in this folder.";

const TOO_LARGE: &str = "Sage did not run Git here because this repository's Git config is too \
     large or unusual to check. Use the terminal for Git in this folder.";

async fn read_parallel_caps(
    root: &Path,
    authority: Option<&GitRootAuthority>,
    repository: &AdmittedRepository,
) -> parallel_limits::ParallelLimits {
    let values = probe_git(
        root,
        authority,
        Some(repository),
        &parallel_limits::PROBE_ARGS,
        parallel_limits::MAX_PROBE_BYTES,
    )
    .await;
    parallel_limits::ParallelLimits::from_probe(values.as_ref().ok())
}

async fn listed_config_refusal(
    root: &Path,
    authority: Option<&GitRootAuthority>,
    repository: &AdmittedRepository,
    listing: &[u8],
    message: fn(&[u8]) -> Option<String>,
) -> AppResult<Option<Refusal>> {
    if let Some(message) = message(listing) {
        return Ok(Some(Refusal::Config(message)));
    }
    for key in path_protection_keys(listing) {
        let value = probe_git(
            root,
            authority,
            Some(repository),
            &["config", "--type=bool", "--get", key],
            64,
        )
        .await?;
        if !value.status.success() || value.stdout_truncated || value.stdout.trim_ascii() != b"true"
        {
            return Ok(Some(Refusal::Config(path_protection_refusal(key))));
        }
    }
    Ok(None)
}

async fn probe_git(
    root: &Path,
    authority: Option<&GitRootAuthority>,
    repository: Option<&AdmittedRepository>,
    args: &[&str],
    stdout_limit: usize,
) -> AppResult<GitOutput> {
    let authority = authority.map(GitRootAuthority::try_clone).transpose()?;
    crate::process::run_admitted(
        root,
        args,
        stdout_limit,
        GitProcessPolicy::read(budget::READ),
        authority,
        repository,
    )
    .await
}

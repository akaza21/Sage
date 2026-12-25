use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use sage_core::{error::AppResult, win32_path::authority_path_key};

const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const PROBE_FLOOR: std::time::Duration = std::time::Duration::from_millis(250);
pub(super) const TOTAL_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FolderIdentity {
    folder: PathBuf,
    working_tree: Option<OsString>,
}

impl FolderIdentity {
    pub(super) fn overlaps(&self, other: &Self) -> bool {
        match (&self.working_tree, &other.working_tree) {
            (Some(own), Some(other)) => own == other,
            _ => self.folder.starts_with(&other.folder) || other.folder.starts_with(&self.folder),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Classification {
    pub unverified: Vec<String>,
    pub unrelated: BTreeMap<String, Vec<String>>,
}

pub(super) async fn identify_bounded(
    root: &Path,
    deadline: tokio::time::Instant,
) -> Option<FolderIdentity> {
    if tokio::time::Instant::now() >= deadline {
        return None;
    }
    tokio::time::timeout_at(
        deadline.min(tokio::time::Instant::now() + PROBE_TIMEOUT),
        identify(root),
    )
    .await
    .ok()?
    .ok()
}

async fn identify(root: &Path) -> AppResult<FolderIdentity> {
    let canonical = tokio::fs::canonicalize(root).await?;
    let folder = PathBuf::from(authority_path_key(&canonical));
    for ancestor in canonical.ancestors() {
        let dot_git = ancestor.join(".git");
        match tokio::fs::symlink_metadata(&dot_git).await {
            Ok(_) => {
                return Ok(FolderIdentity {
                    folder,
                    working_tree: Some(authority_path_key(ancestor)),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(FolderIdentity {
        folder,
        working_tree: None,
    })
}

pub(super) async fn classify(
    target: &FolderIdentity,
    roots: &[(String, String)],
    deadline: tokio::time::Instant,
) -> Classification {
    classify_with(target, roots, deadline, |folder| {
        let root = PathBuf::from(folder);
        async move { identify_bounded(&root, deadline).await }
    })
    .await
}

async fn classify_with<F, Fut>(
    target: &FolderIdentity,
    roots: &[(String, String)],
    deadline: tokio::time::Instant,
    mut probe: F,
) -> Classification
where
    F: FnMut(&str) -> Fut,
    Fut: std::future::Future<Output = Option<FolderIdentity>>,
{
    let mut seen = BTreeMap::<&str, Option<bool>>::new();
    let mut projects = BTreeMap::<&str, (Option<bool>, Vec<String>)>::new();
    let mut unprobed = roots
        .iter()
        .map(|(_, folder)| folder.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len() as u32;
    for (project, folder) in roots {
        let shares = match seen.get(folder.as_str()) {
            Some(known) => *known,
            None => {
                let now = tokio::time::Instant::now();
                let known = if now >= deadline {
                    None
                } else {
                    let left = deadline - now;
                    let budget = (left / unprobed)
                        .max(PROBE_FLOOR)
                        .min(left)
                        .min(PROBE_TIMEOUT);
                    tokio::time::timeout_at(now + budget, probe(folder))
                        .await
                        .ok()
                        .flatten()
                        .map(|identity| identity.overlaps(target))
                };
                unprobed -= 1;
                seen.insert(folder, known);
                known
            }
        };
        let entry = projects.entry(project).or_insert((Some(false), Vec::new()));
        entry.0 = match (entry.0, shares) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (None, _) | (_, None) => None,
            _ => Some(false),
        };
        entry.1.push(folder.clone());
    }
    let mut classification = Classification::default();
    for (project, (shares, mut folders)) in projects {
        match shares {
            Some(true) => {}
            None => classification.unverified.push(project.to_owned()),
            Some(false) => {
                folders.sort();
                classification.unrelated.insert(project.to_owned(), folders);
            }
        }
    }
    classification
}

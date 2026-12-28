use std::path::PathBuf;

use sage_workspace_notify::WorkspaceNotifyBatch;
use tokio::sync::broadcast;

const CAPACITY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    Created,
    Changed,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesOnDisk {
    pub root: PathBuf,
    pub files: Vec<(PathBuf, FileChange)>,
}

pub(crate) struct OnDisk(broadcast::Sender<FilesOnDisk>);

impl Default for OnDisk {
    fn default() -> Self {
        Self(broadcast::channel(CAPACITY).0)
    }
}

impl OnDisk {
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<FilesOnDisk> {
        self.0.subscribe()
    }

    pub(crate) fn tell(&self, roots: &[(String, PathBuf)], batch: &WorkspaceNotifyBatch) {
        if self.0.receiver_count() == 0 {
            return;
        }
        for (root_id, root) in roots {
            let of_root = batch.notices.iter().filter(|n| n.root_id == *root_id);
            let files: Vec<_> = of_root
                .filter_map(|notice| {
                    let path = &notice.relative_path;
                    let change = match notice.kind.as_str() {
                        "resync" => return Some((root.clone(), FileChange::Changed)),
                        _ if path == ".git" || path.starts_with(".git/") => return None,
                        "created" => FileChange::Created,
                        "changed" => FileChange::Changed,
                        "deleted" => FileChange::Deleted,
                        _ => return None,
                    };
                    Some((root.join(path), change))
                })
                .collect();
            if !files.is_empty() {
                let root = root.clone();
                let _ = self.0.send(FilesOnDisk { root, files });
            }
        }
    }
}

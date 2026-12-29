use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sage_acp_core::read_diff_text;
use sage_acp_store::TurnWorkspaceOperation;
use sage_core::limits::DIFF_SIDE_BYTES_MAX;
use sage_git::run_git;
use sage_workspace::{RootIdentity, root_identity_path};
use tokio::task::{JoinSet, spawn_blocking};

use super::{
    BaselineCapture, WorkspaceMark, capture::CAPTURE_DEADLINE, capture_after,
    capture_uncached_baseline, diff_marks, edits_of_others::with_edits_of_others,
    history::HeadMark,
};

const KEPT_TEXT_BYTES: usize = 16 * 1024 * 1024;
const START_REPORT_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileText {
    Missing,
    Text(String),
    Unreadable,
}

impl FileText {
    pub(crate) fn read_now(root: &Path, path: &str) -> Self {
        root_identity_path(root).map_or(Self::Unreadable, |identity| {
            Self::read(root, identity, path)
        })
    }

    fn read(root: &Path, identity: RootIdentity, path: &str) -> Self {
        match read_diff_text(root, identity, path) {
            Some(text) => Self::Text(text),
            None if root.join(path).symlink_metadata().is_err() => Self::Missing,
            None => Self::Unreadable,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::Missing => Some(""),
            Self::Text(text) => Some(text),
            Self::Unreadable => None,
        }
    }
}

pub(crate) struct CommandFileChange {
    pub(crate) path: String,
    pub(crate) before: FileText,
    pub(crate) after: FileText,
}

pub(crate) enum FolderBeforeCommand {
    Read(Box<TreeBeforeCommand>),
    Failed(PathBuf),
}

impl FolderBeforeCommand {
    pub(crate) async fn take(root: PathBuf) -> Option<Self> {
        let taken = SystemTime::now();
        let mark = match capture_uncached_baseline(&root).await {
            BaselineCapture::Captured(mark) if !mark.truncated => mark,
            BaselineCapture::Captured(_) | BaselineCapture::Unsupported => return None,
            BaselineCapture::Failed => return Some(Self::failed(root)),
        };
        let folder = root.clone();
        let tree = spawn_blocking(move || TreeBeforeCommand::read(folder, taken, *mark)).await;
        Some(match tree {
            Ok(Some(tree)) => Self::Read(Box::new(tree)),
            _ => Self::failed(root),
        })
    }

    fn failed(root: PathBuf) -> Self {
        tracing::warn!("Files changed by a command are not listed: reading the folder failed");
        Self::Failed(root)
    }

    pub(crate) fn is_read(&self) -> bool {
        matches!(self, Self::Read(_))
    }

    pub(crate) fn root(&self) -> &Path {
        match self {
            Self::Read(tree) => &tree.root,
            Self::Failed(root) => root,
        }
    }

    pub(crate) fn note_reported_edit(&mut self, path: String, text: FileText) {
        if let Self::Read(tree) = self {
            tree.texts.remove(&path);
            keep_text(&mut tree.texts, &path, text);
        }
    }

    pub(crate) async fn changes_since(
        self,
        started: SystemTime,
        session: &str,
    ) -> Option<(Self, Vec<CommandFileChange>)> {
        match self {
            Self::Read(tree) => {
                let root = tree.root.clone();
                Some(match tree.changes_since(started, session).await {
                    Some((tree, changes)) => (Self::Read(Box::new(tree)), changes),
                    None => (Self::failed(root), Vec::new()),
                })
            }
            Self::Failed(root) => {
                let mut folder = Self::take(root).await?;
                if let Self::Read(tree) = &mut folder {
                    tree.reports_commands_from = SystemTime::now() + START_REPORT_DELAY;
                }
                Some((folder, Vec::new()))
            }
        }
    }
}

pub(crate) struct TreeBeforeCommand {
    root: PathBuf,
    identity: RootIdentity,
    taken: SystemTime,
    reports_commands_from: SystemTime,
    mark: WorkspaceMark,
    texts: HashMap<String, FileText>,
}

impl TreeBeforeCommand {
    fn read(root: PathBuf, taken: SystemTime, mark: WorkspaceMark) -> Option<Self> {
        let mut tree = Self {
            identity: root_identity_path(&root).ok()?,
            root,
            taken,
            reports_commands_from: UNIX_EPOCH,
            mark,
            texts: HashMap::new(),
        };
        for path in tree.mark.entries.keys() {
            let text = FileText::read(&tree.root, tree.identity, path);
            keep_text(&mut tree.texts, path, text);
        }
        Some(tree)
    }

    async fn changes_since(
        mut self,
        started: SystemTime,
        session: &str,
    ) -> Option<(Self, Vec<CommandFileChange>)> {
        let taken = SystemTime::now();
        let after = capture_after(&self.root, &self.mark).await?;
        let found = diff_marks(&self.mark, &after);
        if !found.tracked || found.truncated {
            return None;
        }
        let (root, identity) = (self.root.clone(), self.identity);
        let found = spawn_blocking(move || {
            found
                .changes
                .into_iter()
                .map(|change| {
                    let text = FileText::read(&root, identity, &change.relative_path);
                    (change, text)
                })
                .collect::<Vec<_>>()
        })
        .await
        .ok()?;
        let between_commands = started
            .checked_sub(START_REPORT_DELAY)
            .and_then(|started| Some(nanos(self.taken)?..nanos(started)?));
        let mut changes = Vec::new();
        let mut committed = JoinSet::new();
        for (change, text) in found {
            let path = change.relative_path;
            let (was, is) = (self.mark.entries.get(&path), after.entries.get(&path));
            let known = self.texts.remove(&path);
            keep_text(&mut self.texts, &path, text.clone());
            let someone_elses = is
                .and_then(|entry| entry.modified_nanos)
                .zip(between_commands.as_ref())
                .is_some_and(|(modified, between)| between.contains(&modified));
            let only_status_moved = was.zip(is).is_some_and(|(was, is)| {
                was.len.is_some() && (was.len, was.modified_nanos) == (is.len, is.modified_nanos)
            });
            if someone_elses || only_status_moved || known.as_ref() == Some(&text) {
                continue;
            }
            let before = match (known, &self.mark.head) {
                (Some(known), _) => known,
                (None, _) if was.is_some() => FileText::Unreadable,
                (None, Some(HeadMark::Commit(head)))
                    if change.operation != TurnWorkspaceOperation::Created =>
                {
                    let (root, index) = (self.root.clone(), changes.len());
                    let version = format!("{head}:{path}");
                    committed.spawn(async move { (index, committed_text(&root, &version).await) });
                    FileText::Unreadable
                }
                (None, _) => FileText::Missing,
            };
            changes.push(CommandFileChange {
                path,
                before,
                after: text,
            });
        }
        let _ = tokio::time::timeout(CAPTURE_DEADLINE, async {
            while let Some(read) = committed.join_next().await {
                if let Ok((index, text)) = read {
                    changes[index].before = text;
                }
            }
        })
        .await;
        let (session, root, since) = (session.to_owned(), self.root.clone(), self.taken);
        let mut changes = spawn_blocking(move || {
            for change in &mut changes {
                let file = (root.as_path(), change.path.as_str());
                let texts = change.before.as_str().zip(change.after.as_str());
                let before =
                    texts.and_then(|texts| with_edits_of_others(&session, file, since, texts));
                if let Some(before) = before {
                    change.before = if change.after.as_str() == Some(&before) {
                        change.after.clone()
                    } else {
                        FileText::Text(before)
                    };
                }
            }
            changes
        })
        .await
        .ok()?;
        changes.retain(|change| {
            started >= self.reports_commands_from
                && (change.before != change.after || change.before == FileText::Unreadable)
        });
        let dirty: HashSet<_> = after.entries.keys().collect();
        self.texts.retain(|path, _| dirty.contains(path));
        self.mark = after;
        self.taken = taken;
        Some((self, changes))
    }
}

fn keep_text(texts: &mut HashMap<String, FileText>, path: &str, text: FileText) {
    let kept: usize = texts
        .values()
        .filter_map(FileText::as_str)
        .map(str::len)
        .sum();
    if text
        .as_str()
        .is_some_and(|text| kept + text.len() <= KEPT_TEXT_BYTES)
    {
        texts.insert(path.to_owned(), text);
    }
}

fn nanos(time: SystemTime) -> Option<u64> {
    u64::try_from(time.duration_since(UNIX_EPOCH).ok()?.as_nanos()).ok()
}

async fn committed_text(root: &Path, version: &str) -> FileText {
    let args = ["cat-file", "--filters", version];
    run_git(root, &args, DIFF_SIDE_BYTES_MAX)
        .await
        .ok()
        .filter(|output| {
            output.succeeded() && !output.stdout_truncated && !output.stdout.contains(&0)
        })
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map_or(FileText::Unreadable, FileText::Text)
}

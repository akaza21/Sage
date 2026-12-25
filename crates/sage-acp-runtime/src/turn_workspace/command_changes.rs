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
    capture_uncached_baseline, diff_marks, history::HeadMark,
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

pub(crate) struct TreeBeforeCommand {
    pub(crate) root: PathBuf,
    identity: RootIdentity,
    taken: SystemTime,
    mark: WorkspaceMark,
    texts: HashMap<String, FileText>,
}

impl TreeBeforeCommand {
    pub(crate) async fn take(root: PathBuf) -> Option<Self> {
        let taken = SystemTime::now();
        let BaselineCapture::Captured(mark) = capture_uncached_baseline(&root).await else {
            return None;
        };
        if mark.truncated {
            return None;
        }
        spawn_blocking(move || {
            let mut tree = Self {
                identity: root_identity_path(&root).ok()?,
                root,
                taken,
                mark: *mark,
                texts: HashMap::new(),
            };
            for path in tree.mark.entries.keys() {
                let text = FileText::read(&tree.root, tree.identity, path);
                keep_text(&mut tree.texts, path, text);
            }
            Some(tree)
        })
        .await
        .ok()?
    }

    pub(crate) fn note_reported_edit(&mut self, path: String, text: FileText) {
        self.texts.remove(&path);
        keep_text(&mut self.texts, &path, text);
    }

    pub(crate) async fn changes_since(
        mut self,
        started: SystemTime,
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
                    let has_crlf = text.as_str().is_none_or(|text| text.contains("\r\n"));
                    committed.spawn(async move {
                        (index, committed_text(&root, &version, has_crlf).await)
                    });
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
        changes.retain(|change| {
            change.before != change.after || change.before == FileText::Unreadable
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

async fn committed_text(root: &Path, version: &str, has_crlf: bool) -> FileText {
    let keep_lf = ["-c", "core.autocrlf=input"];
    let settings = if has_crlf { &[][..] } else { &keep_lf };
    let args = [settings, &["cat-file", "--filters", version]].concat();
    run_git(root, &args, DIFF_SIDE_BYTES_MAX)
        .await
        .ok()
        .filter(|output| {
            output.succeeded() && !output.stdout_truncated && !output.stdout.contains(&0)
        })
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map_or(FileText::Unreadable, FileText::Text)
}

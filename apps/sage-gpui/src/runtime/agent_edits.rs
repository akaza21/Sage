use std::collections::HashSet;

use sage_acp_store::{FileEdit, SavedEdit, chat_file_edits, last_edit_of_each_file};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use sage_domain::resource::ResourceRef;
use sage_git::file_history::files_committed_since;
use similar::{Change, ChangeTag, TextDiff};

use super::BackendRuntime;

const MAX_EDITED_FILES: usize = 2000;

pub type ChatTurn = (String, Option<String>);

pub(crate) fn diff_line(change: Change<&str>, is_numbered: bool) -> DiffLine {
    let number = |index: Option<usize>| {
        let line = index.filter(|_| is_numbered)?.saturating_add(1);
        Some(u32::try_from(line).unwrap_or(u32::MAX))
    };
    DiffLine {
        kind: match change.tag() {
            ChangeTag::Equal => "context",
            ChangeTag::Insert => "added",
            ChangeTag::Delete => "removed",
        }
        .to_owned(),
        old_line: number(change.old_index()),
        new_line: number(change.new_index()),
        text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
    }
}

fn hunks_of(edit: &SavedEdit, file: &str) -> Vec<DiffHunk> {
    let [mut old, mut new] =
        [&edit.old_text, &edit.new_text].map(|text| text.replace("\r\n", "\n"));
    let is_placed = !new.is_empty() && file.matches(&new).count() == 1;
    if is_placed {
        old = file.replacen(&new, &old, 1);
        new = file.to_owned();
    }
    let diff = TextDiff::from_lines(&old, &new);
    let mut hunks = Vec::new();
    for hunk in diff.unified_diff().iter_hunks() {
        let header = is_placed.then(|| hunk.header().to_string());
        let lines = hunk.iter_changes().map(|line| diff_line(line, is_placed));
        hunks.push(DiffHunk {
            header: header.unwrap_or_else(|| "Line numbers unknown".into()),
            lines: lines.collect(),
        });
    }
    hunks
}

impl BackendRuntime {
    pub fn file_edits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileEdit>> {
        let ResourceRef {
            root_id,
            relative_path,
        } = resource;
        sage_acp_store::file_edits(self.database(), project_id, root_id, relative_path, count)
            .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))
    }

    pub fn chat_diff(
        &self,
        project_id: &str,
        (chat_id, turn_id): &ChatTurn,
        resource: &ResourceRef,
        git: AppResult<FileDiff>,
    ) -> (AppResult<FileDiff>, bool) {
        let read = || -> AppResult<Vec<SavedEdit>> {
            let (root_id, path) = (&resource.root_id, &resource.relative_path);
            let (database, turn_id) = (self.database(), turn_id.as_deref());
            let edits = chat_file_edits(database, project_id, root_id, path, chat_id, turn_id)
                .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))?;
            let has_git = matches!(&git, Ok(diff) if diff.binary || !diff.hunks.is_empty());
            if let Some(first) = edits.first().filter(|_| has_git) {
                let workspace = self.workspace_for_root(project_id, root_id)?;
                let since = first.edited_at / 1000;
                let on_any_branch = ["HEAD", "--branches", "--", path];
                let committed = files_committed_since(&workspace, since, &on_any_branch);
                if !self.inner.tokio.block_on(committed)?.contains_key(path) {
                    return Ok(Vec::new());
                }
            }
            Ok(edits)
        };
        let edits = read().unwrap_or_else(|error| {
            tracing::warn!(%error, "Failed to read the edits saved with a chat");
            Vec::new()
        });
        if edits.is_empty() {
            return (git, false);
        }
        let file = self.read_text_file(project_id, resource);
        let file = file.map_or_else(|_| String::new(), |file| file.content.replace("\r\n", "\n"));
        let hunks = edits.iter().flat_map(|edit| hunks_of(edit, &file));
        let diff = FileDiff {
            resource: resource.clone(),
            hunks: hunks.collect(),
            binary: false,
            truncated: false,
        };
        (Ok(diff), true)
    }

    pub fn uncommitted_agent_edits(
        &self,
        project_id: &str,
        root_id: &str,
        changed: &HashSet<String>,
    ) -> AppResult<Vec<(String, FileEdit)>> {
        let mut edits =
            last_edit_of_each_file(self.database(), project_id, root_id, MAX_EDITED_FILES)
                .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))?;
        edits.retain(|(path, _)| changed.contains(path));
        let Some(oldest) = edits.iter().map(|(_, edit)| edit.edited_at).min() else {
            return Ok(edits);
        };
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let mut paths = Vec::with_capacity(edits.len() + 1);
        paths.push("--");
        paths.extend(edits.iter().map(|(path, _)| path.as_str()));
        let committed = files_committed_since(&workspace, oldest / 1000, &paths);
        let committed = self.inner.tokio.block_on(committed)?;
        edits.retain(|(path, edit)| {
            let last_commit = committed.get(path);
            last_commit.is_none_or(|seconds| edit.edited_at > seconds * 1000)
        });
        Ok(edits)
    }
}

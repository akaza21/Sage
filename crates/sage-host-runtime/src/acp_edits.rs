//! Agent edit diffs, child subagent transcripts, background terminal/activity controls,
//! and sent-picture history.

use std::collections::HashSet;

use sage_acp_core::{BackgroundTerminal, NativeRpcReply, SessionControlError, TerminalAction};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_protocol::session_control::SessionControl;
use sage_acp_service::{ChildTranscriptRead, ChildTranscriptReadError, TerminalsError};
use sage_acp_store::{
    ChildTranscriptScope, FileEdit, SavedEdit, chat_file_edits, last_edit_of_each_file,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{DiffHunk, DiffLine, FileDiff};
use sage_domain::resource::ResourceRef;
use sage_git::file_history::files_committed_since;
use sage_host_protocol::rpc::GitShows;
use similar::TextDiff;

use crate::acp_ops::{ChatTurn, diff_line};
use crate::acp_session::invalid_request;
use crate::local_engine::{LocalHostEngine, Picture};

const MAX_EDITED_FILES: usize = 2000;

fn hunks_of(edit: &SavedEdit, file: &str) -> Vec<DiffHunk> {
    let [mut old, mut new] =
        [&edit.old_text, &edit.new_text].map(|text| text.replace("\r\n", "\n"));
    let is_placed = !new.is_empty() && file.matches(&new).count() == 1;
    if is_placed {
        old = file.replacen(&new, &old, 1);
        new = file.to_owned();
    }
    let diff = TextDiff::from_lines(&old, &new);
    let hunks = |around: usize, is_numbered: bool| {
        let mut hunks = Vec::new();
        for hunk in diff.unified_diff().context_radius(around).iter_hunks() {
            let header = is_numbered.then(|| hunk.header().to_string());
            let lines = hunk.iter_changes().map(|line| diff_line(line, is_numbered));
            hunks.push(DiffHunk {
                header: header.unwrap_or_else(|| "Line numbers unknown".into()),
                lines: lines.collect(),
            });
        }
        hunks
    };
    if is_placed {
        return hunks(3, true);
    }
    let file: Vec<&str> = file.lines().collect();
    let found = |around| -> Option<Vec<_>> {
        let hunks = hunks(around, true).into_iter();
        hunks.map(|hunk| found_in(&file, hunk)).collect()
    };
    let found = (0..=3).rev().find_map(found);
    found.unwrap_or_else(|| hunks(3, false))
}

fn found_in(file: &[&str], mut hunk: DiffHunk) -> Option<DiffHunk> {
    let kept = |line: &&DiffLine| line.new_line.is_some();
    let written: Vec<&str> = hunk
        .lines
        .iter()
        .filter(kept)
        .map(|line| &*line.text)
        .collect();
    let first = hunk.lines.iter().find_map(|line| line.new_line)?;
    let mut places = (1..).zip(file.windows(written.len()));
    let (at, _) = places.find(|(_, part)| **part == *written)?;
    if places.any(|(_, part)| *part == *written) {
        return None;
    }
    hunk.header = format!("@@ +{at},{} @@", written.len());
    for line in &mut hunk.lines {
        for number in [&mut line.old_line, &mut line.new_line]
            .into_iter()
            .flatten()
        {
            *number = (*number + at).saturating_sub(first);
        }
    }
    Some(hunk)
}

fn places(hunk: &DiffHunk) -> Vec<u32> {
    let first = hunk.lines.iter().find_map(|line| line.new_line);
    let Some(mut at) = first.map(|first| first.saturating_sub(1)) else {
        return Vec::new();
    };
    let place = |line: &DiffLine| {
        at = line.new_line.unwrap_or(at);
        at
    };
    hunk.lines.iter().map(place).collect()
}

fn lines_gained<'a>(hunks: impl Iterator<Item = &'a DiffHunk>) -> Vec<(u32, i64)> {
    let mut gained = Vec::new();
    for hunk in hunks {
        for (line, at) in hunk.lines.iter().zip(places(hunk)) {
            match (line.old_line, line.new_line) {
                (None, Some(_)) => gained.push((at, 1)),
                (Some(_), None) => gained.push((at, -1)),
                _ => {}
            }
        }
    }
    gained.sort_unstable();
    let mut total = 0;
    for (_, lines) in &mut gained {
        total += *lines;
        *lines = total;
    }
    gained
}

fn count_from_before_all_edits(edits: &mut [Vec<DiffHunk>]) {
    let gained_above = |gained: &[(u32, i64)], at: u32| {
        let above = gained.partition_point(|(place, _)| *place < at);
        above.checked_sub(1).map_or(0, |last| gained[last].1)
    };
    let by_all = lines_gained(edits.iter().flatten());
    for hunks in edits {
        let by_this = lines_gained(hunks.iter());
        for hunk in hunks {
            let places = places(hunk);
            let mut is_moved = false;
            for (line, at) in hunk.lines.iter_mut().zip(places) {
                let at = line.new_line.unwrap_or(at + 1);
                let by_others = gained_above(&by_all, at) - gained_above(&by_this, at);
                if let Some(number) = line.old_line.as_mut().filter(|_| by_others != 0) {
                    *number = u32::try_from(i64::from(*number) - by_others).unwrap_or(1);
                    is_moved = true;
                }
            }
            let mut written = hunk.lines.iter().filter_map(|line| line.new_line);
            if let Some(first) = written.next().filter(|_| is_moved) {
                hunk.header = format!("@@ +{first},{} @@", written.count() + 1);
            }
        }
    }
}

pub fn git_shows(git: &AppResult<FileDiff>) -> GitShows {
    let is_added = |hunk: &DiffHunk| hunk.lines.iter().all(|line| line.old_line.is_none());
    match git {
        Ok(diff) if diff.binary => GitShows::Changes,
        Ok(diff) if diff.hunks.is_empty() => GitShows::Nothing,
        Ok(diff) if diff.hunks.iter().all(is_added) => GitShows::NewFile,
        Ok(_) => GitShows::Changes,
        Err(_) => GitShows::Nothing,
    }
}

impl LocalHostEngine {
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
        turn: &ChatTurn,
        resource: &ResourceRef,
        git: AppResult<FileDiff>,
    ) -> (AppResult<FileDiff>, bool) {
        match self.saved_chat_diff(project_id, turn, resource, git_shows(&git)) {
            Ok(Some(diff)) => (Ok(diff), true),
            Ok(None) => (git, false),
            Err(error) => {
                tracing::warn!(%error, "Failed to read the edits saved with a chat");
                (git, false)
            }
        }
    }

    pub(crate) fn saved_chat_diff(
        &self,
        project_id: &str,
        (chat_id, turn_id): &ChatTurn,
        resource: &ResourceRef,
        git: GitShows,
    ) -> AppResult<Option<FileDiff>> {
        let read = || -> AppResult<Vec<SavedEdit>> {
            let (root_id, path) = (&resource.root_id, &resource.relative_path);
            let edits = chat_file_edits(
                self.database(),
                project_id,
                root_id,
                path,
                chat_id,
                turn_id.as_deref(),
            )
            .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))?;
            let is_git_right = |first: &&SavedEdit| match git {
                GitShows::Nothing => false,
                GitShows::Changes => true,
                GitShows::NewFile => turn_id.is_none() || first.old_text.is_empty(),
            };
            if let Some(first) = edits.first().filter(is_git_right) {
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
        let edits = read()?;
        if edits.is_empty() {
            return Ok(None);
        }
        let file = self.read_text_file(project_id, resource);
        let file = file.map_or_else(|_| String::new(), |file| file.content.replace("\r\n", "\n"));
        let mut hunks: Vec<_> = edits.iter().map(|edit| hunks_of(edit, &file)).collect();
        count_from_before_all_edits(&mut hunks);
        let diff = FileDiff {
            resource: resource.clone(),
            hunks: hunks.concat(),
            binary: false,
            truncated: false,
        };
        Ok(Some(diff))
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

    pub fn read_child_transcript(
        &self,
        owner: RuntimeOwner,
        item_id: String,
        child_thread_id: String,
    ) -> Result<ChildTranscriptRead, ChildTranscriptReadError> {
        let parent_thread_id = sage_acp_store::child_thread_parent_id(
            self.database(),
            &item_id,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            owner.runtime_epoch.get() as i64,
            &child_thread_id,
        )
        .map_err(|_| ChildTranscriptReadError::Unavailable)?
        .ok_or(ChildTranscriptReadError::Unavailable)?;
        let scope = ChildTranscriptScope {
            owner,
            item_id,
            parent_thread_id,
            child_thread_id,
        };
        self.inner.acp.read_child_transcript(scope)
    }

    pub fn stop_session_activity(&self, owner: RuntimeOwner, activity_key: &str) -> AppResult<()> {
        let activity_id = sage_acp_store::session_activity_id(
            self.database(),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            activity_key,
        )
        .map_err(invalid_request)?
        .ok_or_else(|| invalid_request("Background activity is no longer running."))?;
        self.inner
            .acp
            .control_session(owner, SessionControl::StopActivity { activity_id })
            .map_err(invalid_request)?;
        Ok(())
    }

    pub fn control_mcp_servers(
        &self,
        harness_id: &str,
        control: SessionControl,
    ) -> AppResult<NativeRpcReply> {
        self.harness_definitions()
            .into_iter()
            .find(|harness| harness.id == harness_id)
            .and_then(|harness| {
                self.inner
                    .acp
                    .control_binding(harness.binding_id.as_deref()?, control)
            })
            .ok_or_else(|| {
                AppError::InvalidRequest(
                    "Send a message in a chat with this agent, then refresh.".into(),
                )
            })?
            .map_err(|error| {
                let message = match error {
                    SessionControlError::Refused(Some(reason)) => reason.as_str().to_owned(),
                    SessionControlError::Refused(None) => "This agent doesn't answer that.".into(),
                    SessionControlError::Unavailable => {
                        "The agent is busy. Try again shortly.".into()
                    }
                    SessionControlError::Late => {
                        "No answer yet. An MCP server may still be starting. Refresh in a moment."
                            .into()
                    }
                    _ => "The agent did not answer. Try again.".into(),
                };
                AppError::InvalidRequest(message)
            })
    }

    pub fn background_terminals(
        &self,
        owner: RuntimeOwner,
        action: TerminalAction,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        self.inner.acp.background_terminals(owner, action)
    }

    pub fn pictures_sent_with_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> AppResult<Vec<Picture>> {
        let gone = || {
            AppError::InvalidRequest(
                "Sage no longer has a picture of this message in full size, so it was not sent. \
                 Attach the picture again and send the message."
                    .into(),
            )
        };
        sage_acp_store::pictures_sent_with_message(self.database(), session_id, message_id)
            .map_err(|_| gone())?
            .into_iter()
            .map(|sent| {
                let original = self.inner.sent_originals.of(&sent.bytes);
                let whole = (!sent.may_be_reduced).then_some((sent.media_type, sent.bytes));
                original.or(whole).ok_or_else(gone)
            })
            .collect()
    }
}

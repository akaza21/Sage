//! Stages, unstages or undoes one block of a changed file. A block is one run
//! of changed lines. Every action names the version it was shown at, and is
//! refused once the file, the index or HEAD no longer match it.

use std::io::Read;

use sage_core::error::{AppError, AppResult};
use sage_domain::{editor::FileDiff, resource::ResourceRef};
use sage_workspace::{
    MAX_EDITABLE_BYTES, Workspace,
    checked_write::{Existing, write_checked},
    open_workspace_text_file,
};
use sha2::{Digest, Sha256};

use crate::{
    GitProcessPolicy, RepositoryBoundary,
    block_patch::{Block, parse, splice},
    budget,
    diff::{GitDiffScope, MAX_DIFF_BYTES},
    diff_parse::parse_unified_diff,
    ensure_success,
    mutation::validate_resource_identity,
    oid::{MAX_GIT_OID_BYTES, bounded_oid},
    workspace::{repository_boundary, run_git, run_git_with_policy},
};

const MAX_BLOB_BYTES: usize = MAX_EDITABLE_BYTES as usize;
const MAX_ATTRIBUTE_BYTES: usize = 64 * 1024;
const MAX_RENAME_LIST_BYTES: usize = 4 * 1024 * 1024;

/// Each hunk of `diff` is one block, in the order `change_block` counts them.
#[derive(Debug, Clone)]
pub struct FileBlocks {
    pub diff: FileDiff,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockAction {
    Stage,
    Unstage,
    /// Puts the staged lines back into the file on disk.
    Undo,
}

impl BlockAction {
    fn scope(self) -> GitDiffScope {
        match self {
            Self::Unstage => GitDiffScope::Staged,
            Self::Stage | Self::Undo => GitDiffScope::Unstaged,
        }
    }
}

pub async fn file_blocks(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: GitDiffScope,
) -> AppResult<FileBlocks> {
    let output = raw_diff(workspace, resource, scope).await?;
    Ok(FileBlocks {
        version: version(&output.stdout),
        diff: parse_unified_diff(
            resource,
            &String::from_utf8_lossy(&output.stdout),
            output.stdout_truncated,
        )?,
    })
}

/// `block` is the position in the `FileBlocks` that `version` came from.
pub async fn change_block(
    workspace: &Workspace,
    resource: &ResourceRef,
    shown_version: &str,
    block: usize,
    action: BlockAction,
) -> AppResult<()> {
    let output = raw_diff(workspace, resource, action.scope()).await?;
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "This change is too large to use one block of it".into(),
        ));
    }
    if version(&output.stdout) != shown_version {
        return Err(changed());
    }
    let patch = parse(&output.stdout)?.ok_or_else(changed)?;
    if !matches!(patch.status, b'M' | b'R')
        || ![&patch.old_mode, &patch.new_mode]
            .iter()
            .all(|mode| mode.starts_with("100"))
    {
        return Err(AppError::InvalidRequest(
            "This change covers the whole file. Stage, unstage or undo the file instead".into(),
        ));
    }
    let selected = patch.blocks.get(block).ok_or_else(changed)?;
    if has_filter(workspace, resource).await? {
        return Err(converted());
    }
    if action == BlockAction::Unstage {
        let staged = read_blob(workspace, &patch.new_oid).await?;
        let next = selected.new.replaced(&staged, &selected.old.text);
        let entry = (patch.new_mode.as_str(), patch.new_oid.as_str());
        return write_index(workspace, resource, entry, next).await;
    }
    let staged = read_blob(workspace, &patch.old_oid).await?;
    let compared = patch.changed_content(&staged).ok_or_else(changed)?;
    if has_crlf(&compared) && !has_crlf(&staged) {
        return Err(converted());
    }
    if action == BlockAction::Undo {
        return undo_on_disk(workspace, resource, &compared, selected);
    }
    let next = selected.old.replaced(&staged, &selected.new.text);
    let entry = (patch.old_mode.as_str(), patch.old_oid.as_str());
    write_index(workspace, resource, entry, next).await
}

/// Sage's Git does not load the person's own config, where Git LFS and line
/// ending conversion are usually set up. What it reads from disk can then
/// differ from what the person's Git would store.
fn converted() -> AppError {
    AppError::InvalidRequest(
        "Git stores this file in another form than on disk, so one block of it cannot be used"
            .into(),
    )
}

fn has_crlf(content: &[u8]) -> bool {
    content.windows(2).any(|pair| pair == b"\r\n")
}

async fn has_filter(workspace: &Workspace, resource: &ResourceRef) -> AppResult<bool> {
    let args = ["check-attr", "-z", "filter", "--", &resource.relative_path];
    let output = run_git(workspace, &args, MAX_ATTRIBUTE_BYTES).await?;
    ensure_success(&output)?;
    let value = output.stdout.split(|byte| *byte == 0).nth(2);
    Ok(!matches!(value, Some(b"unspecified" | b"unset")))
}

fn changed() -> AppError {
    AppError::InvalidRequest("The file changed since this block was shown. Look again first".into())
}

fn version(diff: &[u8]) -> String {
    format!("{:x}", Sha256::digest(diff))
}

async fn raw_diff(
    workspace: &Workspace,
    resource: &ResourceRef,
    scope: GitDiffScope,
) -> AppResult<crate::GitOutput> {
    validate_resource_identity(workspace, resource)?;
    if !matches!(
        repository_boundary(workspace).await?,
        RepositoryBoundary::Exact
    ) {
        return Err(AppError::InvalidRequest(
            "Open the repository's own folder to use blocks".into(),
        ));
    }
    let path = resource.relative_path.as_str();
    let output = run_diff(workspace, scope, &[path]).await?;
    if scope == GitDiffScope::Staged
        && parse(&output.stdout).is_ok_and(|patch| patch.is_some_and(|patch| patch.status == b'A'))
        && let Some(source) = rename_source(workspace, path).await?
    {
        return run_diff(workspace, scope, &[&source, path]).await;
    }
    Ok(output)
}

/// The full object ids in the output name the exact content of both sides.
async fn run_diff(
    workspace: &Workspace,
    scope: GitDiffScope,
    paths: &[&str],
) -> AppResult<crate::GitOutput> {
    let mut args = vec![
        "diff",
        "--raw",
        "--patch",
        "-z",
        "--no-abbrev",
        "--full-index",
        "--unified=0",
        "--inter-hunk-context=0",
        "--find-renames",
        "--no-relative",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
    ];
    if scope == GitDiffScope::Staged {
        args.push("--cached");
    }
    args.push("--");
    args.extend(paths);
    let output = run_git_with_policy(
        workspace,
        &args,
        MAX_DIFF_BYTES,
        GitProcessPolicy::user_read(budget::READ),
    )
    .await?;
    ensure_success(&output)?;
    Ok(output)
}

async fn rename_source(workspace: &Workspace, path: &str) -> AppResult<Option<String>> {
    let output = run_git(
        workspace,
        &[
            "diff",
            "--cached",
            "--name-status",
            "--find-renames",
            "--diff-filter=R",
            "--no-relative",
            "-z",
        ],
        MAX_RENAME_LIST_BYTES,
    )
    .await?;
    ensure_success(&output)?;
    let fields = output.stdout.split(|byte| *byte == 0).collect::<Vec<_>>();
    Ok(fields
        .chunks_exact(3)
        .find(|record| record[2] == path.as_bytes())
        .and_then(|record| String::from_utf8(record[1].to_vec()).ok()))
}

async fn read_blob(workspace: &Workspace, oid: &str) -> AppResult<Vec<u8>> {
    let output = run_git(workspace, &["cat-file", "blob", oid], MAX_BLOB_BYTES).await?;
    ensure_success(&output)?;
    if output.stdout_truncated {
        return Err(too_large());
    }
    Ok(output.stdout)
}

fn too_large() -> AppError {
    AppError::ResourceLimit("This file is too large to use one block of it".into())
}

/// Swaps one index entry with `git apply`, which compares the staged content
/// under Git's own index lock. A binary patch without data names both versions
/// by their full ids, so another program's staging is never overwritten.
async fn write_index(
    workspace: &Workspace,
    resource: &ResourceRef,
    (mode, shown_oid): (&str, &str),
    content: Option<Vec<u8>>,
) -> AppResult<()> {
    let policy = GitProcessPolicy::mutation(budget::MUTATION);
    let stored = run_git_with_policy(
        workspace,
        &["hash-object", "-w", "--stdin"],
        MAX_GIT_OID_BYTES,
        policy
            .pre_ref_mutation(budget::MUTATION)
            .with_stdin(content.ok_or_else(changed)?),
    )
    .await?;
    ensure_success(&stored)?;
    let oid = bounded_oid(&stored, "file")?;
    let path = quoted(&resource.relative_path);
    let swap = format!(
        "diff --git \"a/{path}\" \"b/{path}\"\nindex {shown_oid}..{oid} {mode}\n\
         Binary files a and b differ\n"
    );
    let output = run_git_with_policy(
        workspace,
        &["apply", "--cached", "-"],
        MAX_GIT_OID_BYTES,
        policy.with_stdin(swap.into_bytes()),
    )
    .await?;
    let problem = String::from_utf8_lossy(&output.stderr);
    if [
        "does not match the current contents",
        "does not exist in index",
    ]
    .iter()
    .any(|refusal| problem.contains(refusal))
    {
        return Err(changed());
    }
    ensure_success(&output)
}

fn quoted(path: &str) -> String {
    path.chars()
        .map(|char| match char {
            '"' | '\\' => format!("\\{char}"),
            char if char.is_ascii_control() => format!("\\{:03o}", u32::from(char)),
            char => char.to_string(),
        })
        .collect()
}

fn undo_on_disk(
    workspace: &Workspace,
    resource: &ResourceRef,
    compared: &[u8],
    block: &Block,
) -> AppResult<()> {
    let on_disk = read_file(workspace, resource)?;
    let next = without_block(&on_disk, compared, block).ok_or_else(|| {
        AppError::InvalidRequest(
            "The file changed, or Git stores it in another form than on disk. Undo the whole \
             file instead"
                .into(),
        )
    })?;
    let written = write_checked(
        workspace,
        &resource.relative_path,
        &next,
        Existing::Replace,
        || read_file(workspace, resource).is_ok_and(|now| now == on_disk),
    );
    let Err(error) = written else {
        return Ok(());
    };
    match read_file(workspace, resource) {
        Ok(now) if now == next => Ok(()),
        Ok(now) if now == on_disk => Err(AppError::InvalidRequest(format!(
            "This file could not be written, so nothing changed: {error}"
        ))),
        _ => Err(changed()),
    }
}

fn read_file(workspace: &Workspace, resource: &ResourceRef) -> AppResult<Vec<u8>> {
    let file = open_workspace_text_file(
        workspace.root(),
        workspace.root_identity(),
        &resource.relative_path,
        None,
    )?;
    let mut bytes = Vec::new();
    file.take(MAX_EDITABLE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BLOB_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// `compared` is the file as Git read it for the diff: the bytes on disk, or
/// the same lines with CRLF turned into LF.
fn without_block(on_disk: &[u8], compared: &[u8], block: &Block) -> Option<Vec<u8>> {
    let undone = block.new.replaced(compared, &block.old.text)?;
    if on_disk == compared {
        return Some(undone);
    }
    if with_lf(on_disk) != compared {
        return None;
    }
    let lines = compared.iter().filter(|byte| **byte == b'\n').count();
    let restored = if (on_disk.len() - compared.len()) * 2 >= lines {
        with_crlf(&block.old.text)
    } else {
        block.old.text.clone()
    };
    let next = splice(on_disk, block.new.range(on_disk)?, &restored);
    (with_lf(&next) == undone).then_some(next)
}

fn with_lf(content: &[u8]) -> Vec<u8> {
    let mut lines = Vec::with_capacity(content.len());
    for line in content.split_inclusive(|byte| *byte == b'\n') {
        match line.strip_suffix(b"\r\n") {
            Some(text) => {
                lines.extend_from_slice(text);
                lines.push(b'\n');
            }
            None => lines.extend_from_slice(line),
        }
    }
    lines
}

fn with_crlf(content: &[u8]) -> Vec<u8> {
    let mut lines = Vec::with_capacity(content.len());
    for line in content.split_inclusive(|byte| *byte == b'\n') {
        match line.strip_suffix(b"\n") {
            Some(text) => {
                lines.extend_from_slice(text);
                lines.extend_from_slice(b"\r\n");
            }
            None => lines.extend_from_slice(line),
        }
    }
    lines
}

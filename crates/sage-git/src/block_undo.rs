//! Puts the staged lines of one block back into the file on disk, in the line
//! endings that file already has.

use std::io::Read;

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_workspace::{
    MAX_EDITABLE_BYTES, Workspace,
    checked_write::{Existing, write_checked},
    open_workspace_text_file,
};

use crate::{
    block_patch::{Block, splice},
    blocks::{MAX_BLOB_BYTES, changed, too_large},
    ensure_success,
    workspace::run_git,
};

/// A staged version as Git would write it to disk. Filters are refused before.
async fn checked_out(
    workspace: &Workspace,
    resource: &ResourceRef,
    oid: &str,
) -> AppResult<Vec<u8>> {
    let path = format!("--path={}", resource.relative_path);
    let args = ["cat-file", "--filters", &path, oid];
    let output = run_git(workspace, &args, MAX_BLOB_BYTES).await?;
    ensure_success(&output)?;
    Ok(output.stdout)
}

/// `compared` is the file as Git read it for the diff.
pub(crate) async fn undo_on_disk(
    workspace: &Workspace,
    resource: &ResourceRef,
    compared: &[u8],
    block: &Block,
    staged_oid: &str,
) -> AppResult<()> {
    let on_disk = read_file(workspace, resource)?;
    let ending = line_ending(&on_disk);
    let next = match ending {
        Some(_) if on_disk == compared => block.new.replaced(compared, &block.old.text),
        Some(LineEnding::Mixed) => {
            return Err(AppError::InvalidRequest(
                "This file mixes Windows and Unix line endings, and Git changes them. Undo the \
                 whole file instead"
                    .into(),
            ));
        }
        Some(ending) => without_block(&on_disk, compared, block, ending),
        None => {
            let checked_out = checked_out(workspace, resource, staged_oid).await?;
            let ending = line_ending(&checked_out).unwrap_or(LineEnding::Lf);
            without_block(&on_disk, compared, block, ending)
        }
    }
    .ok_or_else(changed)?;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineEnding {
    Lf,
    Crlf,
    Mixed,
}

/// `None` when the file has no line break.
fn line_ending(content: &[u8]) -> Option<LineEnding> {
    content
        .split_inclusive(|byte| *byte == b'\n')
        .filter(|line| line.ends_with(b"\n"))
        .map(|line| match line.ends_with(b"\r\n") {
            true => LineEnding::Crlf,
            false => LineEnding::Lf,
        })
        .reduce(|all, next| if all == next { all } else { LineEnding::Mixed })
}

/// `compared` is the file as Git read it for the diff, with CRLF turned into LF.
fn without_block(
    on_disk: &[u8],
    compared: &[u8],
    block: &Block,
    ending: LineEnding,
) -> Option<Vec<u8>> {
    if with_lf(on_disk) != compared {
        return None;
    }
    let undone = block.new.replaced(compared, &block.old.text)?;
    let restored = match ending {
        LineEnding::Crlf => with_crlf(&block.old.text),
        LineEnding::Lf | LineEnding::Mixed => block.old.text.clone(),
    };
    let next = splice(on_disk, block.new.range(on_disk)?, &restored);
    (with_lf(&next) == with_lf(&undone)).then_some(next)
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
            Some(text) if !text.ends_with(b"\r") => {
                lines.extend_from_slice(text);
                lines.extend_from_slice(b"\r\n");
            }
            _ => lines.extend_from_slice(line),
        }
    }
    lines
}

//! Sage runs no filter program. Storing a file that needs one, such as Git
//! LFS, would put its whole content where Git expects the filtered form.

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{GitProcessPolicy, budget, workspace::run_git_with_policy};

const MAX_LISTING_BYTES: usize = 16 * 1024 * 1024;
const MAX_LFS_POINTER_BYTES: usize = 1024;
const LFS_POINTER_START: &[u8] = b"version https://git-lfs.github.com/spec/";

pub(crate) async fn refuse_filtered_files<'a>(
    workspace: &Workspace,
    paths: impl IntoIterator<Item = &'a String>,
) -> AppResult<()> {
    let present = paths
        .into_iter()
        .filter(|path| {
            std::fs::symlink_metadata(workspace.root().join(path))
                .is_ok_and(|metadata| metadata.is_file())
        })
        .map(String::as_str);
    match filtered(workspace, present).await?.first() {
        Some((path, filter)) => Err(AppError::InvalidRequest(format!(
            "“{path}” needs the Git filter “{filter}”, which Sage does not run. Stage it with Git itself."
        ))),
        None => Ok(()),
    }
}

/// Finds whole files that were staged where a Git LFS pointer belongs.
pub(crate) async fn refuse_staged_without_lfs(workspace: &Workspace) -> AppResult<()> {
    let listing = listing(
        workspace,
        &[
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--diff-filter=AMT",
        ],
        Vec::new(),
    )
    .await?;
    let text = String::from_utf8_lossy(&listing);
    let mut fields = text.split_terminator('\0');
    let mut staged = std::collections::HashMap::new();
    while let Some((entry, path)) = fields.next().zip(fields.next()) {
        let mut entry = entry.split(' ').skip(1);
        if let (Some("100644" | "100755"), Some(oid)) = (entry.next(), entry.nth(1)) {
            staged.insert(path, oid);
        }
    }
    let mut lfs = filtered(workspace, staged.keys().copied()).await?;
    lfs.retain(|(_, filter)| filter == "lfs");
    if lfs.is_empty() {
        return Ok(());
    }
    let oids = |files: &[(String, String)]| {
        files
            .iter()
            .filter_map(|(path, _)| staged.get(path.as_str()))
            .flat_map(|oid| format!("{oid}\n").into_bytes())
            .collect::<Vec<_>>()
    };
    let sizes = self::listing(
        workspace,
        &["cat-file", "--batch-check=%(objectsize)"],
        oids(&lfs),
    )
    .await?;
    let sizes = String::from_utf8_lossy(&sizes)
        .lines()
        .map(|size| size.parse().unwrap_or(usize::MAX))
        .collect::<Vec<_>>();
    if let Some(((path, _), _)) = lfs
        .iter()
        .zip(&sizes)
        .find(|(_, size)| **size > MAX_LFS_POINTER_BYTES)
    {
        return Err(whole_file(path));
    }
    let contents = self::listing(workspace, &["cat-file", "--batch"], oids(&lfs)).await?;
    let mut rest = contents.as_slice();
    for ((path, _), size) in lfs.iter().zip(sizes) {
        let start = rest.iter().position(|byte| *byte == b'\n').map(|at| at + 1);
        let content = start.and_then(|start| rest.get(start..start + size));
        if !content.is_some_and(|c| c.is_empty() || c.starts_with(LFS_POINTER_START)) {
            return Err(whole_file(path));
        }
        rest = start
            .and_then(|start| rest.get(start + size + 1..))
            .unwrap_or_default();
    }
    Ok(())
}

fn whole_file(path: &str) -> AppError {
    AppError::InvalidRequest(format!(
        "“{path}” is staged as a whole file instead of a Git LFS pointer. Run “git add --renormalize” on it, then commit."
    ))
}

async fn filtered(
    workspace: &Workspace,
    paths: impl Iterator<Item = &str>,
) -> AppResult<Vec<(String, String)>> {
    let input = paths
        .flat_map(|path| path.bytes().chain([0]))
        .collect::<Vec<_>>();
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let output = listing(workspace, &["check-attr", "-z", "--stdin", "filter"], input).await?;
    let text = String::from_utf8_lossy(&output);
    let fields = text.split_terminator('\0').collect::<Vec<_>>();
    Ok(fields
        .chunks_exact(3)
        .filter(|field| !matches!(field[2], "unspecified" | "unset" | "set"))
        .map(|field| (field[0].to_owned(), field[2].to_owned()))
        .collect())
}

async fn listing(workspace: &Workspace, args: &[&str], input: Vec<u8>) -> AppResult<Vec<u8>> {
    let policy = GitProcessPolicy::read(budget::READ).with_stdin(input);
    let output = run_git_with_policy(workspace, args, MAX_LISTING_BYTES, policy).await?;
    crate::ensure_success(&output)?;
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(
            "Too many files to check for Git filters at once.".into(),
        ));
    }
    Ok(output.stdout)
}

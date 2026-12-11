use sage_core::error::{AppError, AppResult};

use sage_workspace::Workspace;

pub(crate) const MAX_LOCAL_BRANCHES: usize = 500;
pub(crate) const MAX_BRANCH_NAME_BYTES: usize = 255;
const MAX_BRANCH_LIST_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalBranchList {
    pub(crate) names: Vec<String>,
    pub(crate) truncated: bool,
}

pub(crate) fn parse_local_branches(
    bytes: &[u8],
    output_truncated: bool,
) -> AppResult<LocalBranchList> {
    let bytes = trim_trailing_newlines(bytes);
    let mut names = Vec::new();
    let mut truncated = output_truncated;
    for record in branch_records(bytes, output_truncated)? {
        let name = record.trim_matches(['\r', '\n']);
        if name.is_empty() {
            continue;
        }
        if names.len() == MAX_LOCAL_BRANCHES {
            truncated = true;
            break;
        }
        if !valid_branch_name(name) {
            return Err(AppError::Git("Git returned an invalid branch name".into()));
        }
        names.push(name.to_owned());
    }
    Ok(LocalBranchList { names, truncated })
}

pub(crate) fn compose_current_named_branch(
    mut listed: LocalBranchList,
    current: Option<&str>,
) -> LocalBranchList {
    let Some(name) = named_branch(current) else {
        return listed;
    };
    if listed.names.iter().any(|existing| existing == name) {
        return listed;
    }
    if !valid_branch_name(name) {
        return listed;
    }
    if listed.names.len() >= MAX_LOCAL_BRANCHES {
        listed.truncated = true;
        return listed;
    }
    let insert_at = listed
        .names
        .iter()
        .position(|existing| existing.as_str() > name)
        .unwrap_or(listed.names.len());
    listed.names.insert(insert_at, name.to_owned());
    listed
}

pub(crate) fn named_branch(current: Option<&str>) -> Option<&str> {
    current.filter(|value| !value.ends_with(" (detached)"))
}

pub(crate) async fn list_local_branches(workspace: &Workspace) -> AppResult<LocalBranchList> {
    let output = crate::workspace::run_git(
        workspace,
        &[
            "for-each-ref",
            "--format=%(refname:short)%00",
            "--sort=refname",
            "refs/heads/",
        ],
        MAX_BRANCH_LIST_BYTES,
    )
    .await?;
    crate::ensure_success(&output)?;
    parse_local_branches(&output.stdout, output.stdout_truncated)
}

pub(crate) fn valid_branch_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_BRANCH_NAME_BYTES {
        return false;
    }
    if name.starts_with(['-', '/', '.']) || name.ends_with(['/', '.']) {
        return false;
    }
    if name.ends_with(".lock")
        || name.contains("..")
        || name.contains("//")
        || name.contains("@{")
        || name.contains('\\')
    {
        return false;
    }
    !name
        .chars()
        .any(|ch| ch.is_control() || ch.is_ascii_whitespace() || "~^:?*[".contains(ch))
}

fn branch_records(bytes: &[u8], output_truncated: bool) -> AppResult<Vec<&str>> {
    let fields = if bytes.contains(&0) {
        complete_nul_records(bytes, output_truncated)?
            .split(|byte| *byte == 0)
            .collect::<Vec<_>>()
    } else {
        bytes.split(|byte| *byte == b'\n').collect()
    };
    fields
        .into_iter()
        .map(|record| {
            std::str::from_utf8(record)
                .map_err(|_| AppError::Git("Git returned a non-UTF-8 branch name".into()))
        })
        .collect()
}

fn trim_trailing_newlines(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

fn complete_nul_records(bytes: &[u8], output_truncated: bool) -> AppResult<&[u8]> {
    if bytes.is_empty() {
        return Ok(bytes);
    }
    if !output_truncated && !bytes.ends_with(&[0]) {
        return Err(AppError::Git("Git branch list record is incomplete".into()));
    }
    if !output_truncated {
        return Ok(bytes);
    }
    Ok(bytes
        .iter()
        .rposition(|byte| *byte == 0)
        .map_or(&[][..], |last| &bytes[..=last]))
}

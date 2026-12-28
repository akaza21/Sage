//! Commits of all branches and tags, newest first, one page at a time.
//!
//! Git's `--topo-order` reads the whole history before its first line, which
//! takes seconds in a very large repository. Git's default order is immediate,
//! but can put a parent above its child when both have the same time, as after
//! a rebase. So each page is read a little ahead and put in order here.

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use sage_core::error::{AppError, AppResult};
use sage_domain::{repository::FileChange, resource::ResourceRef};
use sage_workspace::Workspace;

use crate::{
    GitProcessPolicy,
    branch_diff_parse::{MAX_NAME_STATUS_BYTES, parse_name_status},
    budget,
    diff::ONE_COMMIT,
    ensure_success,
    history::admit_subject,
    oid::admit_oid,
    workspace::{run_git, run_git_with_policy},
};

pub const MAX_GRAPH_PAGE: usize = 200;
const MAX_GRAPH_REFRESH: usize = 10_000;
const READ_AHEAD: usize = 200;
const MAX_GRAPH_BYTES: usize = 4 * 1024 * 1024;
const MAX_REFS_BYTES: usize = 4 * 1024 * 1024;
const FORMAT: &str = "--format=%H%x00%P%x00%an%x00%at%x00%D%x00%s";
const FIELDS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphCommit {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    /// 0 when the commit has no readable date.
    pub authored_at: i64,
    /// Full names, such as `refs/heads/main`.
    pub refs: Vec<String>,
    pub is_head: bool,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphPage {
    pub commits: Vec<GraphCommit>,
    pub next: Option<GraphCursor>,
}

/// Keeps the branch tips of the first page, so commits made while scrolling
/// neither repeat nor hide a row. Load the first page again to see them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphCursor {
    #[serde(with = "tips_as_text")]
    tips: Arc<[u8]>,
    skip: usize,
    read_ahead: Vec<GraphCommit>,
}

pub async fn commit_graph(
    workspace: &Workspace,
    from: Option<GraphCursor>,
    count: usize,
) -> AppResult<GraphPage> {
    let count = count.clamp(1, MAX_GRAPH_PAGE);
    let cursor = match from {
        Some(cursor) => cursor,
        None => GraphCursor {
            tips: tips(&graph_refs(workspace).await?),
            skip: 0,
            read_ahead: Vec::new(),
        },
    };
    commit_graph_from_cursor(workspace, cursor, count).await
}

/// Reads up to `count` (clamped to `MAX_GRAPH_REFRESH`) commits using already
/// fetched `graph_refs` output, avoiding a duplicate `graph_refs` call and
/// O(N^2) `--skip` replay on ref updates.
pub async fn commit_graph_with_refs(
    workspace: &Workspace,
    refs: &[u8],
    count: usize,
) -> AppResult<GraphPage> {
    let count = count.clamp(1, MAX_GRAPH_REFRESH);
    let cursor = GraphCursor {
        tips: tips(refs),
        skip: 0,
        read_ahead: Vec::new(),
    };
    commit_graph_from_cursor(workspace, cursor, count).await
}

async fn commit_graph_from_cursor(
    workspace: &Workspace,
    cursor: GraphCursor,
    count: usize,
) -> AppResult<GraphPage> {
    let GraphCursor {
        tips,
        skip,
        read_ahead: mut commits,
    } = cursor;
    if tips.is_empty() {
        return Ok(GraphPage {
            commits: Vec::new(),
            next: None,
        });
    }
    let missing = count + READ_AHEAD - commits.len();
    let output = run_git_with_policy(
        workspace,
        &[
            "log",
            "--stdin",
            "-z",
            &format!("--max-count={}", missing),
            &format!("--skip={skip}"),
            "--decorate=full",
            "--no-show-signature",
            "--no-patch",
            "--encoding=UTF-8",
            FORMAT,
        ],
        MAX_GRAPH_BYTES,
        GitProcessPolicy::user_read(budget::READ).with_stdin(tips.to_vec()),
    )
    .await?;
    ensure_success(&output)?;
    let fields = output.stdout.split(|byte| *byte == 0).collect::<Vec<_>>();
    let mut records = fields.chunks_exact(FIELDS).collect::<Vec<_>>();
    if output.stdout_truncated {
        records.pop();
    }
    let read = records
        .iter()
        .map(|record| parse_commit(record))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| AppError::Git("Git returned an unreadable commit list".into()))?;
    let skip = skip + read.len();
    let more = output.stdout_truncated || read.len() == missing;
    commits.extend(read);
    if more && commits.is_empty() {
        return Err(AppError::ResourceLimit(
            "A commit here is too large to list".into(),
        ));
    }
    let (commits, read_ahead) = children_first(commits, count);
    let next = (more || !read_ahead.is_empty()).then_some(GraphCursor {
        tips,
        skip,
        read_ahead,
    });
    Ok(GraphPage { commits, next })
}

pub async fn commit_files(workspace: &Workspace, oid: &str) -> AppResult<(Vec<FileChange>, bool)> {
    admit_oid(oid)?;
    let mut args = vec![
        "log",
        "--max-count=1",
        "--name-status",
        "--find-renames",
        "-z",
    ];
    args.extend(ONE_COMMIT);
    args.extend([oid, "--"]);
    let output = run_git(workspace, &args, MAX_NAME_STATUS_BYTES).await?;
    ensure_success(&output)?;
    let resource_of = |path: &str| {
        Some(ResourceRef {
            root_id: workspace.root_id().into(),
            relative_path: path.into(),
        })
    };
    parse_name_status(resource_of, &output.stdout, output.stdout_truncated)
}

/// The first `count` commits, each below its children, and the others as read.
fn children_first(commits: Vec<GraphCommit>, count: usize) -> (Vec<GraphCommit>, Vec<GraphCommit>) {
    let places = commits
        .iter()
        .enumerate()
        .map(|(place, commit)| (commit.oid.clone(), place))
        .collect::<HashMap<_, _>>();
    let parents = commits
        .iter()
        .map(|commit| {
            let listed = commit.parents.iter();
            listed
                .filter_map(|oid| places.get(oid).copied())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut children = vec![0_usize; commits.len()];
    for place in parents.iter().flatten() {
        children[*place] += 1;
    }
    let mut ready = (0..commits.len())
        .filter(|place| children[*place] == 0)
        .collect::<BTreeSet<_>>();
    let mut left = commits.into_iter().map(Some).collect::<Vec<_>>();
    let mut page = Vec::with_capacity(count);
    while page.len() < count
        && let Some(place) = ready.pop_first()
    {
        page.extend(left[place].take());
        for parent in &parents[place] {
            children[*parent] -= 1;
            if children[*parent] == 0 {
                ready.insert(*parent);
            }
        }
    }
    (page, left.into_iter().flatten().collect())
}

fn parse_commit(record: &[&[u8]]) -> Option<GraphCommit> {
    let text = |index: usize| std::str::from_utf8(record[index]).ok();
    let decorations = String::from_utf8_lossy(record[4]);
    let mut is_head = false;
    let refs = decorations
        .split(", ")
        .filter(|name| !name.is_empty())
        .filter_map(|name| {
            let name = name.strip_prefix("tag: ").unwrap_or(name);
            let branch = name.strip_prefix("HEAD -> ");
            is_head |= branch.is_some() || name == "HEAD";
            branch
                .or(Some(name))
                .filter(|name| name.starts_with("refs/"))
                .map(str::to_owned)
        })
        .collect();
    Some(GraphCommit {
        oid: text(0)?.into(),
        parents: text(1)?.split_whitespace().map(str::to_owned).collect(),
        author: admit_subject(record[2]),
        authored_at: text(3).and_then(|at| at.parse().ok()).unwrap_or(0),
        refs,
        is_head,
        subject: admit_subject(record[5]),
    })
}

/// The current commit, then every branch and tag with its commit. The list of
/// commits stays the same for as long as this does.
pub async fn graph_refs(workspace: &Workspace) -> AppResult<Vec<u8>> {
    let (head_res, refs_res) = tokio::join!(
        run_git(
            workspace,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            crate::oid::MAX_GIT_OID_BYTES,
        ),
        run_git(
            workspace,
            &[
                "for-each-ref",
                "--format=%(objectname) %(refname)%(HEAD)",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ],
            MAX_REFS_BYTES,
        ),
    );
    let head = head_res?;
    let refs = refs_res?;
    ensure_success(&refs)?;
    let mut listed = head.stdout;
    listed.extend_from_slice(&refs.stdout);
    listed.truncate(
        listed
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |end| end + 1),
    );
    Ok(listed)
}

mod tips_as_text {
    use std::sync::Arc;

    use serde::{Deserialize as _, Deserializer, Serializer, ser::Error as _};

    pub(super) fn serialize<S: Serializer>(tips: &[u8], to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(std::str::from_utf8(tips).map_err(S::Error::custom)?)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<[u8]>, D::Error> {
        String::deserialize(from).map(|tips| tips.into_bytes().into())
    }
}

fn tips(refs: &[u8]) -> Arc<[u8]> {
    refs.split_inclusive(|byte| *byte == b'\n')
        .filter_map(|line| line.split(u8::is_ascii_whitespace).next())
        .flat_map(|oid| oid.iter().copied().chain(*b"\n"))
        .collect()
}

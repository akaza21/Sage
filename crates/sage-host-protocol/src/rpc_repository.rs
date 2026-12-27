use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RepositoryOp {
    BranchHint,
    GraphRefs,
    CommitGraph {
        from: Option<Value>,
    },
    CommitGraphWithRefs {
        #[serde(with = "crate::b64_bytes")]
        refs: Vec<u8>,
        count: usize,
    },
    CommitFiles {
        oid: String,
    },
    FilesSinceBase {
        base: String,
        head: String,
    },
    MergeMessage,
    Stashes,
    SaveStash {
        message: Option<String>,
    },
    RestoreStash {
        oid: String,
        keep: bool,
    },
    DropStash {
        oid: String,
    },
    DeleteMergedBranch {
        branch: String,
    },
    ContinueRebase,
    ContinueCherryPick,
    ContinueRevert,
    AbortSequence,
    UndoLastCommit {
        shown_sha: String,
    },
    AddWorktree {
        branch: String,
        folder: String,
    },
    CheckWorktreeIsFree {
        shown: Value,
        users: Value,
    },
    UnsavedWorktreeWork {
        shown: Value,
    },
    RemoveWorktree {
        shown: Value,
        users: Value,
    },
    RemoveEmptyFolder {
        folder: String,
    },
}

impl RepositoryOp {
    pub const fn changes_repository(&self) -> bool {
        !matches!(
            self,
            Self::BranchHint
                | Self::GraphRefs
                | Self::CommitGraph { .. }
                | Self::CommitGraphWithRefs { .. }
                | Self::CommitFiles { .. }
                | Self::FilesSinceBase { .. }
                | Self::MergeMessage
                | Self::Stashes
                | Self::CheckWorktreeIsFree { .. }
                | Self::UnsavedWorktreeWork { .. }
        )
    }
}

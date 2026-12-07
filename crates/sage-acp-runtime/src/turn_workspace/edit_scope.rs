use sage_acp_store::store::{
    StoreError,
    workspace_queries::{self, TurnEditScopeInputs},
};
use sage_db::database::Database;

use super::shell_classify::shell_command_may_mutate;

#[derive(Debug, PartialEq, Eq)]
pub enum TurnUntrackedEditScope {
    None,
    EditPaths(std::collections::HashSet<String>),
    WorkspaceDiff,
}

pub fn turn_untracked_edit_scope(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<TurnUntrackedEditScope, StoreError> {
    let inputs = workspace_queries::turn_edit_scope_inputs(
        &database.connection(),
        project_id,
        chat_id,
        session_id,
        turn_id,
    )?;
    Ok(classify_edit_scope(inputs))
}

pub fn classify_edit_scope(inputs: TurnEditScopeInputs) -> TurnUntrackedEditScope {
    let TurnEditScopeInputs {
        has_structured_diff,
        tool_rows: rows,
    } = inputs;
    let mut edit_paths = std::collections::HashSet::new();
    let mut has_untracked_edit_without_path = false;
    for (category, summary, label, raw_path) in rows {
        let label_lower = label.to_ascii_lowercase();
        if label_lower.starts_with("sage-browser:")
            || label_lower.starts_with("mcp__sage-browser__")
            || matches!(
                label_lower.as_str(),
                "websearch" | "web search" | "imageview" | "view image" | "switchmode"
            )
        {
            continue;
        }
        match category.as_str() {
            "read" | "search" | "think" | "fetch" | "switchMode" => {}
            "edit" if has_structured_diff => {}
            "edit" => {
                let normalized = raw_path.trim().replace('\\', "/");
                let normalized = normalized.trim_start_matches("./");
                if !normalized.is_empty() && !normalized.starts_with('/') {
                    edit_paths.insert(normalized.to_owned());
                } else {
                    has_untracked_edit_without_path = true;
                }
            }
            "execute" => {
                if shell_command_may_mutate(&summary) {
                    return TurnUntrackedEditScope::WorkspaceDiff;
                }
            }
            _ => return TurnUntrackedEditScope::WorkspaceDiff,
        }
    }
    if has_untracked_edit_without_path {
        TurnUntrackedEditScope::WorkspaceDiff
    } else if !edit_paths.is_empty() {
        TurnUntrackedEditScope::EditPaths(edit_paths)
    } else {
        TurnUntrackedEditScope::None
    }
}

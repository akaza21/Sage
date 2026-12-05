use rusqlite::OptionalExtension;

use super::*;
use crate::project_registry::ProjectRegistryStore;
use crate::turn_workspace::{self, TurnWorkspaceChange};
use sage_acp_protocol::contract::{ClientIntentId, SageAgentSessionId};

pub(super) fn forget_unprepared(
    state: &AppState,
    session: &SageAgentSessionId,
    intent: &ClientIntentId,
) {
    let _ = turn_workspace::forget_unprepared(
        &state.database.connection(),
        session.as_str(),
        intent.as_str(),
    );
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TurnWorkspaceChangesRequest {
    project_id: SageProjectId,
    project_generation: ProjectGeneration,
    chat_id: SageChatId,
    turn_id: sage_acp_protocol::contract::SageTurnId,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnWorkspaceChangesResponse {
    root_id: String,
    tracked: bool,
    truncated: bool,
    changes: Vec<TurnWorkspaceChange>,
}

pub(super) async fn mark_before_prompt(
    state: &AppState,
    transition: crate::state::ActiveProjectContext<'_>,
    client_intent_id: &ClientIntentId,
    session_id: &SageAgentSessionId,
) {
    mark_before_prompt_with(
        state,
        transition,
        client_intent_id,
        session_id,
        |path| async move { turn_workspace::capture_baseline(&path).await },
    )
    .await;
}

async fn mark_before_prompt_with<
    F: std::future::Future<Output = turn_workspace::BaselineCapture>,
>(
    state: &AppState,
    transition: crate::state::ActiveProjectContext<'_>,
    client_intent_id: &ClientIntentId,
    session_id: &SageAgentSessionId,
    capture: impl FnOnce(std::path::PathBuf) -> F,
) {
    let root = state.database.selected_project_root_authority(&transition);
    // Capturing Git evidence is optional and must never own the project lock.
    drop(transition);
    let Ok(root) = root else { return };
    let registered = state
        .database
        .write_connection()
        .ok()
        .and_then(|mut connection| {
            turn_workspace::remember(
                &mut connection,
                session_id.as_str(),
                client_intent_id.as_str(),
                root.scope().2.as_str(),
                root.as_path(),
                None,
            )
            .ok()
        });
    if registered != Some(true) {
        return;
    }
    let captured = capture(root.as_path().to_path_buf()).await;
    let connection = state.database.connection();
    let result = match captured {
        turn_workspace::BaselineCapture::Captured(mark) => turn_workspace::publish_baseline(
            &connection,
            session_id.as_str(),
            client_intent_id.as_str(),
            Some(*mark),
        ),
        turn_workspace::BaselineCapture::Unsupported => turn_workspace::publish_baseline(
            &connection,
            session_id.as_str(),
            client_intent_id.as_str(),
            None,
        ),
        turn_workspace::BaselineCapture::Failed => turn_workspace::publish_baseline_failure(
            &connection,
            session_id.as_str(),
            client_intent_id.as_str(),
        ),
    };
    drop(connection);
    if let Err(error) = result {
        tracing::warn!(?error, "Workspace baseline was not saved");
        forget_unprepared(state, session_id, client_intent_id);
    }
}

/// Reacquires project authority after the capture, which ran without it. A
/// project switch or a Chat archive during the capture advanced the
/// transition epoch, so the send fails here as stale, undispatched, and its
/// workspace mark is forgotten.
pub(super) async fn relock_after_capture<'a>(
    state: &'a AppState,
    project_id: &SageProjectId,
    generation: ProjectGeneration,
    session_id: &SageAgentSessionId,
    client_intent_id: &ClientIntentId,
) -> Result<crate::state::ActiveProjectContext<'a>, AcpIpcError> {
    lock_acp_context(state, project_id, generation)
        .await
        .inspect_err(|_| forget_unprepared(state, session_id, client_intent_id))
}

#[tauri::command]
pub async fn get_acp_turn_workspace_changes(
    state: State<'_, AppState>,
    request: TurnWorkspaceChangesRequest,
) -> Result<TurnWorkspaceChangesResponse, AcpIpcError> {
    let (transition, _snapshot) = snapshot_for(
        &state,
        request.project_id.clone(),
        request.project_generation,
        request.chat_id.clone(),
    )
    .await?;
    let root = state
        .database
        .selected_project_root_authority(&transition)
        .map_err(|_| AcpIpcError::Unavailable {
            reason: crate::acp::ipc::AcpUnavailableReason::CapabilityUnavailable,
            message: safe_message("The selected project root is unavailable."),
        })?;
    let connection = state.database.connection();
    let turn: Option<(String, String)> = connection
        .query_row(
            concat!(
                "SELECT t.client_intent_id,t.session_id FROM turns t
                 WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?3 AND t.terminal_at IS NOT NULL AND ",
                crate::acp::store::turn_undo::visible_turn!("t.session_id", "t.id")
            ),
            rusqlite::params![
                request.project_id.as_str(),
                request.chat_id.as_str(),
                request.turn_id.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| store_error(crate::acp::store::StoreError::Database(error)))?;
    let changes = match turn {
        Some((key, session)) => match turn_untracked_edit_scope(
            &connection,
            request.project_id.as_str(),
            request.chat_id.as_str(),
            &session,
            request.turn_id.as_str(),
        )
        .map_err(store_error)?
        {
            TurnUntrackedEditScope::None => turn_workspace::TurnWorkspaceChanges {
                tracked: true,
                truncated: false,
                changes: Vec::new(),
            },
            TurnUntrackedEditScope::EditPaths(paths) => {
                let loaded =
                    turn_workspace::load(&connection, &session, &key, root.scope().2.as_str())
                        .map_err(store_error)?;
                turn_workspace::filter_touched_paths(loaded, &paths)
            }
            TurnUntrackedEditScope::WorkspaceDiff => {
                turn_workspace::load(&connection, &session, &key, root.scope().2.as_str())
                    .map_err(store_error)?
            }
        },
        _ => turn_workspace::TurnWorkspaceChanges::untracked(),
    };
    Ok(TurnWorkspaceChangesResponse {
        root_id: root.scope().2.as_str().to_owned(),
        tracked: changes.tracked,
        truncated: changes.truncated,
        changes: changes.changes,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TurnUntrackedEditScope {
    None,
    EditPaths(std::collections::HashSet<String>),
    WorkspaceDiff,
}

/// Only turns that executed a mutating shell/MCP tool (or an `edit` tool that
/// emitted no structured `fileChangeDiff`) can legitimately have untracked
/// working-tree edits. Read-only, plan-only, read-only shell inspection, and
/// pure structured-edit turns must never absorb unrelated external repo changes.
#[cfg(test)]
pub(super) fn turn_may_have_untracked_workspace_edits(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<bool, crate::acp::store::StoreError> {
    Ok(
        turn_untracked_edit_scope(connection, project_id, chat_id, session_id, turn_id)?
            != TurnUntrackedEditScope::None,
    )
}

pub(crate) fn turn_untracked_edit_scope(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<TurnUntrackedEditScope, crate::acp::store::StoreError> {
    let has_structured_diff: bool = connection.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM items d
            WHERE d.project_id=?1 AND d.chat_id=?2 AND d.session_id=?3 AND d.turn_id=?4
              AND d.kind = 'fileChangeDiff'
        )",
        rusqlite::params![project_id, chat_id, session_id, turn_id],
        |row| row.get(0),
    )?;
    let mut statement = connection.prepare(
        "SELECT
            COALESCE(
                json_extract(i.payload_json, '$.payload.category'),
                json_extract(i.payload_json, '$.category'),
                'other'
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.inputSummary'),
                json_extract(i.payload_json, '$.payload.label'),
                json_extract(i.payload_json, '$.payload.presentation.summary'),
                json_extract(i.payload_json, '$.payload.title'),
                json_extract(i.payload_json, '$.inputSummary'),
                json_extract(i.payload_json, '$.label'),
                json_extract(i.payload_json, '$.title'),
                ''
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.label'),
                json_extract(i.payload_json, '$.label'),
                ''
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.path'),
                json_extract(i.payload_json, '$.payload.filePath'),
                json_extract(i.payload_json, '$.payload.targetPath'),
                json_extract(i.payload_json, '$.path'),
                ''
            )
         FROM items i
         WHERE i.project_id=?1 AND i.chat_id=?2 AND i.session_id=?3 AND i.turn_id=?4
           AND i.kind IN ('toolCall', 'toolUpdateResult')
           AND COALESCE(i.tool_state, '') NOT IN ('declined', 'cancelled')",
    )?;
    let rows = statement.query_map(
        rusqlite::params![project_id, chat_id, session_id, turn_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )?;
    let mut edit_paths = std::collections::HashSet::new();
    let mut has_untracked_edit_without_path = false;
    for row in rows {
        let (category, summary, label, raw_path) = row?;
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
                    return Ok(TurnUntrackedEditScope::WorkspaceDiff);
                }
            }
            _ => return Ok(TurnUntrackedEditScope::WorkspaceDiff),
        }
    }
    if has_untracked_edit_without_path {
        Ok(TurnUntrackedEditScope::WorkspaceDiff)
    } else if !edit_paths.is_empty() {
        Ok(TurnUntrackedEditScope::EditPaths(edit_paths))
    } else {
        Ok(TurnUntrackedEditScope::None)
    }
}

/// Strips harmless stderr/null redirections (`2>&1`, `2>/dev/null`, `2>NUL`,
/// `>/dev/null`) and unwraps outer shell wrappers (`bash -lc "..."`, `cmd /c ...`,
/// `powershell -Command "..."`) before checking each pipeline segment.
fn unwrap_shell_command(command: &str) -> String {
    let mut current = command.trim();
    for _ in 0..3 {
        let stripped = current
            .strip_prefix("bash -lc ")
            .or_else(|| current.strip_prefix("bash -c "))
            .or_else(|| current.strip_prefix("sh -lc "))
            .or_else(|| current.strip_prefix("sh -c "))
            .or_else(|| current.strip_prefix("cmd /c "))
            .or_else(|| current.strip_prefix("cmd /C "))
            .or_else(|| current.strip_prefix("powershell -Command "))
            .or_else(|| current.strip_prefix("powershell -NoProfile -Command "))
            .or_else(|| current.strip_prefix("pwsh -Command "))
            .or_else(|| current.strip_prefix("pwsh -NoProfile -Command "));
        let Some(inner) = stripped else { break };
        let inner = inner.trim();
        current = if (inner.starts_with('"') && inner.ends_with('"') && inner.len() >= 2)
            || (inner.starts_with('\'') && inner.ends_with('\'') && inner.len() >= 2)
        {
            &inner[1..inner.len() - 1]
        } else {
            inner
        };
    }
    current
        .replace("2>&1", " ")
        .replace("2>/dev/null", " ")
        .replace("2> /dev/null", " ")
        .replace(">/dev/null", " ")
        .replace("2>NUL", " ")
        .replace("2>nul", " ")
        .replace("2>$null", " ")
}

/// Conservative classifier for shell commands: defaults to `true` (may mutate)
/// and returns `false` only when every pipeline/chain segment is a known
/// read-only inspection command without redirection or mutating operators.
fn shell_command_may_mutate(command: &str) -> bool {
    let cleaned = unwrap_shell_command(command);
    let trimmed = cleaned.trim();
    if trimmed.is_empty()
        || trimmed.contains('>')
        || trimmed.contains('`')
        || trimmed.contains("$(")
        || trimmed.contains('\n')
    {
        return true;
    }
    for segment in trimmed.split(['|', ';', '&']) {
        let seg = segment.trim();
        if seg.is_empty() {
            continue;
        }
        let mut words = seg.split_whitespace();
        let Some(mut first) = words.next() else {
            continue;
        };
        if matches!(first, "command" | "env") {
            let Some(next) = words.next() else {
                continue;
            };
            first = next;
        }
        let bin = first
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(first)
            .trim_end_matches(".exe")
            .to_ascii_lowercase();
        let rest: Vec<&str> = words.collect();
        let read_only = match bin.as_str() {
            "ls" | "dir" | "pwd" | "cat" | "head" | "tail" | "wc" | "rg" | "grep" | "egrep"
            | "fgrep" | "which" | "where" | "type" | "stat" | "file" | "echo" | "printf"
            | "tree" | "sort" | "uniq" | "cut" | "tr" | "awk" | "get-content" | "get-childitem"
            | "select-string" | "measure-object" | "select-object" | "where-object" => true,
            "find" => !rest
                .iter()
                .any(|w| matches!(*w, "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir")),
            "sed" => !rest
                .iter()
                .any(|w| *w == "-i" || w.starts_with("-i") || *w == "--in-place"),
            "git" => {
                matches!(
                    rest.first().copied(),
                    Some(
                        "status"
                            | "diff"
                            | "log"
                            | "show"
                            | "ls-files"
                            | "rev-parse"
                            | "branch"
                            | "grep"
                            | "blame"
                            | "describe"
                            | "shortlog"
                            | "ls-tree"
                            | "cat-file"
                    )
                ) && !rest
                    .iter()
                    .any(|w| matches!(*w, "-d" | "-D" | "-m" | "-M" | "--delete" | "--move"))
            }
            _ => false,
        };
        if !read_only {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests;

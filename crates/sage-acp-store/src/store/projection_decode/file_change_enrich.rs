use rusqlite::params;

use crate::StoreError;
use crate::projection::{ItemContent, ItemProjection, ToolPresentation};
use sage_acp_protocol::{
    contract::{BoundedVec, SageRootId},
    intent::SafeResourceLocation,
    lifecycle::ToolState,
};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::{ItemRow, decode_item};

const CROSS_PAGE_DIFF_LOOKAHEAD: i64 = 64;

struct DiffMeta {
    index: usize,
    resources: Vec<SafeResourceLocation>,
    original_resources: Vec<SafeResourceLocation>,
    additions: Option<u64>,
    deletions: Option<u64>,
}

struct FileToolSlot {
    index: usize,
    eligible: bool,
    resources: Vec<SafeResourceLocation>,
}

fn sum_opt(acc: &mut Option<u64>, next: Option<u64>) {
    if let Some(value) = next {
        *acc = Some(acc.unwrap_or(0).saturating_add(value));
    }
}

fn file_tool_resources(presentation: &ToolPresentation) -> Option<&[SafeResourceLocation]> {
    match presentation {
        ToolPresentation::Edit { resources, .. }
        | ToolPresentation::Create { resources, .. }
        | ToolPresentation::Delete { resources, .. }
        | ToolPresentation::Move { resources, .. } => Some(resources.as_slice()),
        _ => None,
    }
}

/// Fetches a bounded look-ahead of newer `fileChangeDiff`/`toolCall` rows past a 256-item page
/// boundary so edits near the end of an older page still receive their diff counts without
/// crossing a later edit on the same resource.
pub(in crate::store) fn load_trailing_diff_context(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    from_ordinal: i64,
    project_roots: &[SageRootId],
) -> Result<Vec<ItemProjection>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT id,project_id,chat_id,session_id,turn_id,runtime_epoch,
                ordinal,origin,activity_id,kind,lifecycle,tool_state,
                external_item_id,payload_json,payload_bytes,payload_digest,
                revision,created_at,updated_at,terminal_at
         FROM items
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
           AND ordinal>=?5 AND kind IN ('fileChangeDiff','toolCall')
         ORDER BY ordinal ASC, id ASC LIMIT ?6",
    )?;
    let mut rows = statement.query(params![
        project_id,
        chat_id,
        session_id,
        turn_id,
        from_ordinal,
        CROSS_PAGE_DIFF_LOOKAHEAD,
    ])?;
    let mut trailing = Vec::new();
    while let Some(row) = rows.next()? {
        let item = ItemRow {
            id: row.get(0)?,
            project_id: row.get(1)?,
            chat_id: row.get(2)?,
            session_id: row.get(3)?,
            turn_id: row.get(4)?,
            runtime_epoch: row.get(5)?,
            ordinal: row.get(6)?,
            origin: row.get(7)?,
            activity_id: row.get(8)?,
            kind: row.get(9)?,
            lifecycle: row.get(10)?,
            tool_state: row.get(11)?,
            external_item_id: row.get(12)?,
            payload_json: row.get(13)?,
            payload_bytes: row.get(14)?,
            payload_digest: row.get(15)?,
            revision: row.get(16)?,
            created_at: row.get(17)?,
            updated_at: row.get(18)?,
            terminal_at: row.get(19)?,
        };
        trailing.push(decode_item(item, None, project_roots)?);
    }
    Ok(trailing)
}

/// Derives `Edit`/`Create`/`Delete`/`Move` line counts (and `Move.original_resources`) once in
/// the shared store layer from persisted `FileChangeDiff` items in the same turn so every
/// harness projects identical counts without adapter-specific duplication.
pub(in crate::store) fn enrich_file_change_presentations(
    items: &mut [ItemProjection],
    trailing_items: &[ItemProjection],
) {
    let page_len = items.len();
    let mut diffs = Vec::new();
    let mut file_tools = Vec::new();
    for (idx, item) in items.iter().chain(trailing_items.iter()).enumerate() {
        match &item.content {
            ItemContent::FileChangeDiff { changes, .. } => {
                let mut resources = Vec::new();
                let mut original_resources = Vec::new();
                let (mut additions, mut deletions) = (None::<u64>, None::<u64>);
                for change in changes.as_slice() {
                    resources.push(change.resource.clone());
                    if let Some(orig) = &change.original_resource {
                        original_resources.push(orig.clone());
                    }
                    sum_opt(&mut additions, change.additions.map(u64::from));
                    sum_opt(&mut deletions, change.deletions.map(u64::from));
                }
                diffs.push(DiffMeta {
                    index: idx,
                    resources,
                    original_resources,
                    additions,
                    deletions,
                });
            }
            ItemContent::ToolCall { presentation, .. } => {
                if let Some(resources) = file_tool_resources(presentation) {
                    file_tools.push(FileToolSlot {
                        index: idx,
                        eligible: !matches!(
                            item.tool_state,
                            Some(ToolState::Failed | ToolState::Declined)
                        ),
                        resources: resources.to_vec(),
                    });
                }
            }
            _ => {}
        }
    }
    if diffs.is_empty() || file_tools.is_empty() {
        return;
    }

    let mut used = vec![false; diffs.len()];
    for (pos, slot) in file_tools.iter().enumerate() {
        if slot.index >= page_len || !slot.eligible {
            continue;
        }
        let tool_idx = slot.index;
        let next_tool_idx = file_tools
            .get(pos + 1)
            .map_or(usize::MAX, |next| next.index);
        let ItemContent::ToolCall { presentation, .. } = &mut items[tool_idx].content else {
            continue;
        };
        let (tool_resources, additions, deletions, move_originals) = match presentation {
            ToolPresentation::Edit {
                resources,
                additions,
                deletions,
                ..
            }
            | ToolPresentation::Create {
                resources,
                additions,
                deletions,
                ..
            }
            | ToolPresentation::Delete {
                resources,
                additions,
                deletions,
                ..
            } => (resources.as_slice(), additions, deletions, None),
            ToolPresentation::Move {
                resources,
                original_resources,
                additions,
                deletions,
                ..
            } => (
                resources.as_slice(),
                additions,
                deletions,
                Some(original_resources),
            ),
            _ => continue,
        };

        let mut matched = Vec::new();
        for (di, diff) in diffs.iter().enumerate() {
            if used[di] || diff.index <= tool_idx || diff.index >= next_tool_idx {
                continue;
            }
            if tool_resources.is_empty()
                || diff.resources.iter().any(|r| tool_resources.contains(r))
            {
                matched.push(di);
            }
        }
        // For concurrent edits to distinct files whose diffs arrive after the next tool call,
        // scan forward only until another file tool names an overlapping resource.
        if matched.is_empty() && !tool_resources.is_empty() {
            let same_resource_barrier = file_tools[pos + 1..]
                .iter()
                .find(|later| later.resources.iter().any(|r| tool_resources.contains(r)))
                .map_or(usize::MAX, |later| later.index);
            if let Some((di, _)) = diffs.iter().enumerate().find(|(di, diff)| {
                !used[*di]
                    && diff.index > tool_idx
                    && diff.index < same_resource_barrier
                    && diff.resources.iter().any(|r| tool_resources.contains(r))
            }) {
                matched.push(di);
            }
        }
        if matched.is_empty() {
            continue;
        }
        let (mut add_sum, mut del_sum) = (None::<u64>, None::<u64>);
        let mut origs = Vec::new();
        for di in matched {
            used[di] = true;
            sum_opt(&mut add_sum, diffs[di].additions);
            sum_opt(&mut del_sum, diffs[di].deletions);
            origs.extend(diffs[di].original_resources.iter().cloned());
        }
        if add_sum.is_some() {
            *additions = add_sum;
        }
        if del_sum.is_some() {
            *deletions = del_sum;
        }
        if let Some(slot) = move_originals
            && slot.as_slice().is_empty()
            && !origs.is_empty()
        {
            origs.truncate(COMMAND_RESOURCE_LIMIT);
            if let Ok(bounded) = BoundedVec::new("moveOriginalResources", origs) {
                *slot = bounded;
            }
        }
    }
}

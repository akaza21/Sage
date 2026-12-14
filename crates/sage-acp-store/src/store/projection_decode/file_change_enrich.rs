use crate::projection::{ItemContent, ItemProjection, ToolPresentation};
use sage_acp_protocol::{contract::BoundedVec, intent::SafeResourceLocation};
use sage_core::limits::COMMAND_RESOURCE_LIMIT;

struct DiffMeta {
    index: usize,
    resources: Vec<SafeResourceLocation>,
    original_resources: Vec<SafeResourceLocation>,
    additions: Option<u64>,
    deletions: Option<u64>,
}

/// Derives `Edit`/`Create`/`Delete`/`Move` line counts (and `Move.original_resources`) once in
/// the shared store layer from persisted `FileChangeDiff` items in the same turn so every
/// harness projects identical counts without adapter-specific duplication.
pub(in crate::store) fn enrich_file_change_presentations(items: &mut [ItemProjection]) {
    let mut diffs = Vec::new();
    let mut file_tool_indices = Vec::new();
    for (idx, item) in items.iter().enumerate() {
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
                    if let Some(a) = change.additions {
                        additions = Some(additions.unwrap_or(0).saturating_add(u64::from(a)));
                    }
                    if let Some(d) = change.deletions {
                        deletions = Some(deletions.unwrap_or(0).saturating_add(u64::from(d)));
                    }
                }
                diffs.push(DiffMeta {
                    index: idx,
                    resources,
                    original_resources,
                    additions,
                    deletions,
                });
            }
            ItemContent::ToolCall { presentation, .. }
                if matches!(
                    presentation,
                    ToolPresentation::Edit { .. }
                        | ToolPresentation::Create { .. }
                        | ToolPresentation::Delete { .. }
                        | ToolPresentation::Move { .. }
                ) =>
            {
                file_tool_indices.push(idx);
            }
            _ => {}
        }
    }
    if diffs.is_empty() || file_tool_indices.is_empty() {
        return;
    }

    let mut used = vec![false; diffs.len()];
    for (pos, &tool_idx) in file_tool_indices.iter().enumerate() {
        let next_tool_idx = file_tool_indices
            .get(pos + 1)
            .copied()
            .unwrap_or(usize::MAX);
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
        if matched.is_empty()
            && !tool_resources.is_empty()
            && let Some((di, _)) = diffs
                .iter()
                .enumerate()
                .filter(|(di, diff)| {
                    !used[*di] && diff.resources.iter().any(|r| tool_resources.contains(r))
                })
                .min_by_key(|(_, diff)| diff.index.abs_diff(tool_idx))
        {
            matched.push(di);
        }
        if matched.is_empty() {
            continue;
        }
        let (mut add_sum, mut del_sum) = (None::<u64>, None::<u64>);
        let mut origs = Vec::new();
        for di in matched {
            used[di] = true;
            if let Some(a) = diffs[di].additions {
                add_sum = Some(add_sum.unwrap_or(0).saturating_add(a));
            }
            if let Some(d) = diffs[di].deletions {
                del_sum = Some(del_sum.unwrap_or(0).saturating_add(d));
            }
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

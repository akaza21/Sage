use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    file_diff::{PairAdmission, admit_pair},
    intent::{
        FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        ToolCategory, ToolDetail, ToolExecution, UnavailableResourceReason,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use super::{
    IngressError, ItemNormalization, ResourceMapper, ToolRow, is_path, lenient_tool_state,
    one_location, terminal_lifecycle, text,
};

mod patch;

const MAX_FILES_PER_CHANGE: usize = 64;

pub(in crate::incoming) struct FilePair {
    pub old_text: String,
    pub new_text: String,
}

type FileChangeNormalization = (ItemNormalization, Option<FilePair>);

pub(in crate::incoming) struct NormalizedFileEntry {
    pub edit_tool: Option<ItemNormalization>,
    pub diff: ItemNormalization,
    pub pair: Option<FilePair>,
}

pub(in crate::incoming) fn normalize_all<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
    retain_pair: bool,
) -> Result<Vec<NormalizedFileEntry>, IngressError> {
    let changes = item.list("changes").ok_or(IngressError::Malformed)?;
    if changes.is_empty() {
        return Err(IngressError::Malformed);
    }
    let tool_state = lenient_tool_state(item, ItemLifecycle::Completed);
    let mut entries = Vec::with_capacity(changes.len().min(MAX_FILES_PER_CHANGE));
    for raw in changes.iter().take(MAX_FILES_PER_CHANGE) {
        let change = raw.as_object().ok_or(IngressError::Malformed)?;
        let facts = describe_one(change, mapper)?;
        let (diff, pair) = normalize_one(item, change, facts, mapper, retain_pair)?;
        let edit_tool = match tool_state {
            ToolState::Completed | ToolState::InProgress => {
                Some(build_edit_tool(&diff.0, tool_state)?)
            }
            _ => None,
        };
        entries.push(NormalizedFileEntry {
            edit_tool,
            diff,
            pair,
        });
    }
    Ok(entries)
}

pub(super) fn normalize<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
) -> Result<ItemNormalization, IngressError> {
    let changes = item.list("changes").ok_or(IngressError::Malformed)?;
    if changes.len() > 1 {
        // One Edit row naming every file, never an Unsupported pill (`H5`).
        let locations = changes
            .iter()
            .take(MAX_FILES_PER_CHANGE)
            .map(|raw| {
                let change = raw.as_object().ok_or(IngressError::Malformed)?;
                Ok(describe_one(change, mapper)?.resource)
            })
            .collect::<Result<Vec<_>, IngressError>>()?;
        return ToolRow {
            locations: BoundedVec::new("editLocations", locations)?,
            ..ToolRow::new(
                ToolCategory::Edit,
                &format!("Edited {} files", changes.len()),
                lenient_tool_state(item, ItemLifecycle::Completed),
            )
        }
        .build();
    }
    Ok(normalize_all(item, mapper, false)?.remove(0).diff)
}

fn build_edit_tool(
    diff_payload: &NormalizedPayload,
    tool_state: ToolState,
) -> Result<ItemNormalization, IngressError> {
    let NormalizedPayload::FileChangeDiff {
        resource,
        summary,
        additions,
        deletions,
        operation,
        ..
    } = diff_payload
    else {
        return Err(IngressError::Malformed);
    };
    let category = match operation {
        FileChangeOperation::Created => ToolCategory::Create,
        FileChangeOperation::Deleted => ToolCategory::Delete,
        FileChangeOperation::Updated => ToolCategory::Edit,
    };
    let detail = Some(Box::new(ToolDetail::FileChange {
        operation: *operation,
        additions: *additions,
        deletions: *deletions,
        preview_hunk: None,
        original_resources: BoundedVec::default(),
    }));
    ToolRow {
        locations: one_location(Some(resource.clone()))?,
        execution: ToolExecution {
            detail,
            ..Default::default()
        },
        ..ToolRow::new(category, summary.as_str(), tool_state)
    }
    .build()
}

fn normalize_one<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    change: &Map<String, Value>,
    mut facts: FileChangeFacts,
    mapper: &M,
    retain_pair: bool,
) -> Result<FileChangeNormalization, IngressError> {
    let decoded = change.text("diff").map(|diff| match facts.operation {
        FileChangeOperation::Created => patch::raw_content(diff, true),
        FileChangeOperation::Deleted => patch::raw_content(diff, false),
        FileChangeOperation::Updated => patch::decode(diff),
    });
    let mut pair = None;
    let mut admitted = None;
    let mut truncated = matches!(decoded, Some(Err(patch::PatchError::Oversized)));
    if let Some(Ok(patch)) = decoded {
        facts.additions = Some(patch.additions);
        facts.deletions = Some(patch.deletions);
        if retain_pair
            && item.text("status") == Some("completed")
            && let SafeResourceLocation::Resource { resource } = &facts.resource
        {
            let context = patch
                .needs_context()
                .then(|| mapper.read_diff_context(resource))
                .flatten();
            match patch.saved_sides(context.as_deref()) {
                Ok((old_text, new_text)) => {
                    if let PairAdmission::Admitted {
                        old_bytes,
                        new_bytes,
                        digest,
                    } = admit_pair(&old_text, &new_text)
                    {
                        admitted = Some((old_bytes as u64, new_bytes as u64, digest));
                        pair = Some(FilePair { old_text, new_text });
                    } else {
                        truncated = true;
                    }
                }
                Err(patch::PatchError::Oversized) => truncated = true,
                Err(patch::PatchError::Invalid) => {}
            }
        }
    }
    let payload = match admitted {
        Some((old_bytes, new_bytes, digest)) => {
            NormalizedPayload::file_admitted(facts, 0, (old_bytes, new_bytes), digest)
        }
        None => NormalizedPayload::file_summary_only(facts, truncated),
    };
    let refused = terminal_lifecycle(lenient_tool_state(item, ItemLifecycle::Started))
        .filter(|lifecycle| *lifecycle != ItemLifecycle::Completed);
    Ok(((payload, None, refused), pair))
}

fn describe_one<M: ResourceMapper + ?Sized>(
    change: &Map<String, Value>,
    mapper: &M,
) -> Result<FileChangeFacts, IngressError> {
    let kind_obj = change.object("kind");
    let operation = match kind_obj.and_then(|kind| kind.text("type")) {
        Some("add") => FileChangeOperation::Created,
        Some("delete") => FileChangeOperation::Deleted,
        _ => FileChangeOperation::Updated,
    };
    let target_path = kind_obj
        .and_then(|kind| kind.text("move_path"))
        .filter(|path| is_path(path));
    let absolute = match target_path {
        Some(moved) => moved,
        None => text(
            change,
            "path",
            LIMITS.wire.absolute_path_bytes_native_only as usize,
        )?,
    };
    let resource = match mapper.map_existing(absolute) {
        Ok(resource) => SafeResourceLocation::Resource { resource },
        Err(reason @ UnavailableResourceReason::Missing) => {
            mapper.map_missing_display(absolute).map_or_else(
                || SafeResourceLocation::unavailable(reason),
                |gone| SafeResourceLocation::unavailable_with_display(reason, gone),
            )
        }
        Err(reason) => SafeResourceLocation::unavailable(reason),
    };
    let summary = SafeText::new("fileSummary", operation.describe(&resource))?;
    Ok(FileChangeFacts {
        resource,
        summary,
        additions: None,
        deletions: None,
        operation,
    })
}

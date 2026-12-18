use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    declared_test::CommandActivity,
    file_diff::{PairAdmission, admit_pair},
    intent::{
        FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        ToolCategory, ToolDetail, ToolExecution,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use super::{
    IngressError, ItemNormalization, ResourceMapper, ToolPresentationInput, content,
    lenient_tool_state, terminal_lifecycle, text, tool_with_summary_status,
};

mod patch;

const MAX_FILES_PER_CHANGE: usize = 64;

pub(in crate::incoming) struct FilePair {
    pub old_text: String,
    pub new_text: String,
}

type FileChangeNormalization = (ItemNormalization, Option<FilePair>);
type DescribedChange<'a> = (&'a Map<String, Value>, FileChangeFacts);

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
    let changes = item
        .get("changes")
        .and_then(Value::as_array)
        .ok_or(IngressError::Malformed)?;
    if changes.is_empty() {
        return Err(IngressError::Malformed);
    }
    let tool_state = lenient_tool_state(item, ItemLifecycle::Completed);
    let mut entries = Vec::with_capacity(changes.len().min(MAX_FILES_PER_CHANGE));
    for raw in changes.iter().take(MAX_FILES_PER_CHANGE) {
        let change = raw.as_object().ok_or(IngressError::Malformed)?;
        let (_, facts) = describe_one(change, mapper)?;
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

pub(in crate::incoming) fn normalize<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    mapper: &M,
    retain_pair: bool,
) -> Result<FileChangeNormalization, IngressError> {
    let changes = item
        .get("changes")
        .and_then(Value::as_array)
        .ok_or(IngressError::Malformed)?;
    if changes.len() > 1 {
        // One Edit row naming every file, never an Unsupported pill (`H5`).
        let locations = changes
            .iter()
            .take(MAX_FILES_PER_CHANGE)
            .map(|raw| {
                let change = raw.as_object().ok_or(IngressError::Malformed)?;
                Ok(describe_one(change, mapper)?.1.resource)
            })
            .collect::<Result<Vec<_>, IngressError>>()?;
        let tool = tool_with_summary_status(ToolPresentationInput {
            category: ToolCategory::Edit,
            label: &format!("Edited {} files", changes.len()),
            tool_state: lenient_tool_state(item, ItemLifecycle::Completed),
            input_summary: None,
            output_summary: None,
            locations: BoundedVec::new("editLocations", locations).map_err(content)?,
            command_activity: CommandActivity::Ordinary,
            execution: ToolExecution::default(),
        })?;
        return Ok((tool, None));
    }
    let mut entries = normalize_all(item, mapper, retain_pair)?;
    let first = entries.remove(0);
    Ok((first.diff, first.pair))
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
    tool_with_summary_status(ToolPresentationInput {
        category,
        label: summary.as_str(),
        tool_state,
        input_summary: None,
        output_summary: None,
        locations: BoundedVec::new("editLocations", vec![resource.clone()]).map_err(content)?,
        command_activity: CommandActivity::Ordinary,
        execution: ToolExecution {
            detail,
            ..Default::default()
        },
    })
}

fn normalize_one<M: ResourceMapper + ?Sized>(
    item: &Map<String, Value>,
    change: &Map<String, Value>,
    mut facts: FileChangeFacts,
    mapper: &M,
    retain_pair: bool,
) -> Result<FileChangeNormalization, IngressError> {
    let decoded = change
        .get("diff")
        .and_then(Value::as_str)
        .map(|diff| match facts.operation {
            sage_acp_protocol::intent::FileChangeOperation::Created => {
                patch::raw_content(diff, true)
            }
            sage_acp_protocol::intent::FileChangeOperation::Deleted => {
                patch::raw_content(diff, false)
            }
            sage_acp_protocol::intent::FileChangeOperation::Updated => patch::decode(diff),
        });
    let mut pair = None;
    let mut admitted = None;
    let mut truncated = matches!(decoded, Some(Err(patch::PatchError::Oversized)));
    if let Some(Ok(patch)) = decoded {
        facts.additions = Some(patch.additions);
        facts.deletions = Some(patch.deletions);
        if retain_pair
            && item.get("status").and_then(Value::as_str) == Some("completed")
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
    Ok(((payload, None, refused_lifecycle(item)), pair))
}

fn refused_lifecycle(item: &Map<String, Value>) -> Option<ItemLifecycle> {
    match lenient_tool_state(item, ItemLifecycle::Started) {
        state @ (ToolState::Declined | ToolState::Failed) => terminal_lifecycle(state),
        _ => None,
    }
}

fn describe_one<'a, M: ResourceMapper + ?Sized>(
    change: &'a Map<String, Value>,
    mapper: &M,
) -> Result<DescribedChange<'a>, IngressError> {
    let kind_obj = change.get("kind").and_then(Value::as_object);
    let operation = match kind_obj
        .and_then(|kind| kind.get("type"))
        .and_then(Value::as_str)
    {
        Some("add") => sage_acp_protocol::intent::FileChangeOperation::Created,
        Some("delete") => sage_acp_protocol::intent::FileChangeOperation::Deleted,
        _ => sage_acp_protocol::intent::FileChangeOperation::Updated,
    };
    let target_path = kind_obj
        .and_then(|kind| kind.get("move_path"))
        .and_then(Value::as_str)
        .filter(|path| {
            !path.is_empty()
                && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
                && !path.contains('\0')
        });
    let absolute = match target_path {
        Some(moved) => moved,
        None => text(
            change,
            "path",
            LIMITS.wire.absolute_path_bytes_native_only as usize,
        )?,
    };
    let resource = match mapper.map_existing(absolute) {
        Ok(resource) => sage_acp_protocol::intent::SafeResourceLocation::Resource { resource },
        Err(sage_acp_protocol::intent::UnavailableResourceReason::Missing)
            if operation == sage_acp_protocol::intent::FileChangeOperation::Deleted =>
        {
            match mapper.map_missing_display(absolute) {
                Some(display) => {
                    sage_acp_protocol::intent::SafeResourceLocation::unavailable_with_display(
                        sage_acp_protocol::intent::UnavailableResourceReason::Missing,
                        display,
                    )
                }
                None => sage_acp_protocol::intent::SafeResourceLocation::unavailable(
                    sage_acp_protocol::intent::UnavailableResourceReason::Missing,
                ),
            }
        }
        Err(reason) => sage_acp_protocol::intent::SafeResourceLocation::unavailable(reason),
    };
    let verb = match operation {
        sage_acp_protocol::intent::FileChangeOperation::Created => "Created",
        sage_acp_protocol::intent::FileChangeOperation::Updated => "Edited",
        sage_acp_protocol::intent::FileChangeOperation::Deleted => "Deleted",
    };
    let display = match &resource {
        sage_acp_protocol::intent::SafeResourceLocation::Resource { resource }
            if resource.relative_path.as_str().len() <= 480
                && !resource
                    .relative_path
                    .as_str()
                    .chars()
                    .any(char::is_control) =>
        {
            resource.relative_path.as_str()
        }
        _ => "file",
    };
    let summary = SafeText::new("fileSummary", format!("{verb} {display}")).map_err(content)?;
    Ok((
        change,
        FileChangeFacts {
            resource,
            summary,
            additions: None,
            deletions: None,
            operation,
        },
    ))
}

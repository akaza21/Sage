//! Tracks streamed and settled file-change diffs and `FilePair` payloads for
//! Claude Code file tools (`Write`, `Edit`, `MultiEdit`, `NotebookEdit`).

use std::collections::BTreeMap;

use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    file_diff::{PairAdmission, admit_pair, line_change_counts},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef, UnavailableResourceReason,
    },
    lifecycle::ItemLifecycle,
};
use sage_core::limits::{DIFF_SIDE_BYTES_MAX, LIMITS};

use super::super::tools::ToolDiff;
use crate::acp::bindings::adapter::{
    AdapterEvent, AdapterIdentity, AdapterRuntimeError, ResourceMapper,
};
use crate::acp::bindings::standard_acp::sanitize::normalized_label_text;

const DIFFS_PER_TURN: usize = LIMITS.wire.items_per_turn as usize;

#[derive(Debug, Clone)]
struct RecordedDiff {
    tool_id: String,
    external_key: ExternalId,
    path: String,
    old_text: String,
    new_text: String,
    operation: FileChangeOperation,
    additions: Option<u64>,
    deletions: Option<u64>,
    resource: SafeResourceLocation,
    mapped: Option<SafeResourceRef>,
    settled: bool,
}

#[derive(Debug, Default)]
pub(super) struct DiffStore {
    diffs: Vec<RecordedDiff>,
    admitted_pairs: usize,
}

impl DiffStore {
    pub(super) fn clear(&mut self) {
        self.diffs.clear();
        self.admitted_pairs = 0;
    }

    pub(super) fn has_for_tool(&self, tool_id: &str) -> bool {
        self.diffs.iter().any(|entry| entry.tool_id == tool_id)
    }

    /// Computes the tool label from the first file diff when present.
    pub(super) fn tool_label(
        diffs: &[ToolDiff],
        resources: &dyn ResourceMapper,
    ) -> Option<SafeText<512>> {
        let first = diffs.first()?;
        let op = match first.old_text.as_deref() {
            None => FileChangeOperation::Created,
            Some(_) => FileChangeOperation::Updated,
        };
        let mapped = map_diff_resource(&first.path, resources);
        let raw = file_action_label(op, &mapped);
        normalized_label_text::<512>("toolLabel", &raw).ok()
    }

    pub(super) fn open_tool_diffs(
        &mut self,
        tool_id: &str,
        diffs: &[ToolDiff],
        resources: &dyn ResourceMapper,
        make_id: &impl Fn(&ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        for (index, diff) in diffs.iter().enumerate() {
            if self.diffs.len() >= DIFFS_PER_TURN {
                break;
            }
            let key: ExternalId =
                RequiredText::new("externalItemId", format!("{tool_id}:diff:{index}"))
                    .map_err(|_| AdapterRuntimeError::Frame)?;
            let old_text = diff.old_text.as_deref().unwrap_or("");
            let op = if diff.old_text.is_none() {
                FileChangeOperation::Created
            } else {
                FileChangeOperation::Updated
            };
            let counts = line_change_counts(old_text, &diff.new_text);
            let mapped = resources.map_existing(&diff.path);
            let resource = match &mapped {
                Ok(r) => SafeResourceLocation::Resource {
                    resource: r.clone(),
                },
                Err(reason) => SafeResourceLocation::unavailable(*reason),
            };
            let summary = SafeText::new("fileSummary", op.describe(&resource))
                .map_err(|_| AdapterRuntimeError::Frame)?;
            let payload = NormalizedPayload::file_summary_only(
                FileChangeFacts {
                    resource: resource.clone(),
                    summary,
                    additions: counts.map(|(a, _)| a),
                    deletions: counts.map(|(_, d)| d),
                    operation: op,
                },
                false,
            );
            out.push(AdapterEvent::Item {
                id: make_id(&key)?,
                lifecycle: ItemLifecycle::Streaming,
                tool_state: None,
                payload,
            });
            self.diffs.push(RecordedDiff {
                tool_id: tool_id.to_owned(),
                external_key: key,
                path: diff.path.clone(),
                old_text: old_text.to_owned(),
                new_text: diff.new_text.clone(),
                operation: op,
                additions: counts.map(|(a, _)| a),
                deletions: counts.map(|(_, d)| d),
                resource,
                mapped: mapped.ok(),
                settled: false,
            });
        }
        Ok(())
    }

    pub(super) fn settle_tool_diffs(
        &mut self,
        tool_id: &str,
        succeeded: bool,
        resources: &dyn ResourceMapper,
        make_id: &impl Fn(&ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        for diff in &mut self.diffs {
            if diff.tool_id != tool_id || diff.settled {
                continue;
            }
            diff.settled = true;
            if succeeded
                && diff.mapped.is_none()
                && let Ok(fresh) = resources.map_existing(&diff.path)
            {
                diff.resource = SafeResourceLocation::Resource {
                    resource: fresh.clone(),
                };
                diff.mapped = Some(fresh);
            }
            let summary = SafeText::new("fileSummary", diff.operation.describe(&diff.resource))
                .map_err(|_| AdapterRuntimeError::Frame)?;
            let facts = FileChangeFacts {
                resource: diff.resource.clone(),
                summary,
                additions: diff.additions,
                deletions: diff.deletions,
                operation: diff.operation,
            };
            let over_side_cap = diff.old_text.len() > DIFF_SIDE_BYTES_MAX
                || diff.new_text.len() > DIFF_SIDE_BYTES_MAX;
            if succeeded
                && diff.mapped.is_some()
                && self.admitted_pairs < DIFFS_PER_TURN
                && !over_side_cap
                && let PairAdmission::Admitted {
                    old_bytes,
                    new_bytes,
                    digest,
                } = admit_pair(&diff.old_text, &diff.new_text)
            {
                self.admitted_pairs += 1;
                let id = make_id(&diff.external_key)?;
                out.push(AdapterEvent::Item {
                    id: id.clone(),
                    lifecycle: ItemLifecycle::Completed,
                    tool_state: None,
                    payload: NormalizedPayload::file_admitted(
                        facts,
                        0,
                        (old_bytes as u64, new_bytes as u64),
                        digest,
                    ),
                });
                out.push(AdapterEvent::FilePair {
                    id,
                    external_item_id: diff.external_key.clone(),
                    old_text: diff.old_text.clone(),
                    new_text: diff.new_text.clone(),
                });
            } else {
                out.push(AdapterEvent::Item {
                    id: make_id(&diff.external_key)?,
                    lifecycle: ItemLifecycle::Completed,
                    tool_state: None,
                    payload: NormalizedPayload::file_summary_only(
                        facts,
                        succeeded && over_side_cap,
                    ),
                });
            }
        }
        Ok(())
    }

    pub(super) fn drain_remaining(
        &mut self,
        succeeded: bool,
        resources: &dyn ResourceMapper,
        make_id: &impl Fn(&ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let tool_ids: Vec<String> = self
            .diffs
            .iter()
            .filter(|diff| !diff.settled)
            .map(|diff| diff.tool_id.clone())
            .collect();
        let mut seen = BTreeMap::new();
        for tool_id in tool_ids {
            if seen.insert(tool_id.clone(), ()).is_none() {
                self.settle_tool_diffs(&tool_id, succeeded, resources, make_id, out)?;
            }
        }
        self.clear();
        Ok(())
    }
}

fn map_diff_resource(path: &str, resources: &dyn ResourceMapper) -> SafeResourceLocation {
    match resources.map_existing(path) {
        Ok(resource) => SafeResourceLocation::Resource { resource },
        Err(UnavailableResourceReason::Missing) => match resources.map_missing_display(path) {
            Some(resource) => SafeResourceLocation::Resource { resource },
            None => SafeResourceLocation::unavailable(UnavailableResourceReason::Missing),
        },
        Err(reason) => SafeResourceLocation::unavailable(reason),
    }
}

pub(super) fn file_action_label(
    operation: FileChangeOperation,
    resource: &SafeResourceLocation,
) -> String {
    let target = match resource {
        SafeResourceLocation::Resource { resource } => {
            let file_name = resource
                .relative_path
                .as_str()
                .rsplit('/')
                .next()
                .unwrap_or(resource.relative_path.as_str());
            if file_name.is_empty() {
                "file"
            } else {
                file_name
            }
        }
        SafeResourceLocation::Unavailable { .. } => "file",
    };
    match operation {
        FileChangeOperation::Created => format!("Created {target}"),
        FileChangeOperation::Updated => format!("Edited {target}"),
        FileChangeOperation::Deleted => format!("Deleted {target}"),
    }
}

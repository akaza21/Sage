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

use super::super::tools::{ToolDiff, ToolSpec};
use sage_acp_core::{AdapterEvent, AdapterIdentity, AdapterRuntimeError, ResourceMapper};
use sage_acp_core::{normalized_label_text, push_pending_change, sanitize_permission_cwd};

const DIFFS_PER_TURN: usize = LIMITS.wire.items_per_turn as usize;

#[derive(Debug, Clone)]
struct RecordedDiff {
    tool_id: String,
    external_key: ExternalId,
    path: String,
    old_text: String,
    new_text: String,
    whole_file: bool,
    operation: FileChangeOperation,
    additions: Option<u64>,
    deletions: Option<u64>,
    resource: SafeResourceLocation,
    mapped: Option<SafeResourceRef>,
    settled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DiffSummary {
    pub(super) operation: FileChangeOperation,
    pub(super) additions: Option<u64>,
    pub(super) deletions: Option<u64>,
}

#[derive(Debug, Default)]
pub(super) struct DiffStore {
    diffs: Vec<RecordedDiff>,
    admitted_pairs: usize,
}

pub(super) struct SettleDiffParams<'a> {
    pub(super) tool_id: &'a str,
    pub(super) succeeded: bool,
    pub(super) is_create: bool,
    pub(super) original_file: Option<&'a str>,
}

impl DiffStore {
    pub(super) fn clear(&mut self) {
        self.diffs.clear();
        self.admitted_pairs = 0;
    }

    pub(super) fn has_for_tool(&self, tool_id: &str) -> bool {
        self.diffs.iter().any(|entry| entry.tool_id == tool_id)
    }

    pub(super) fn tool_label(
        diffs: &[ToolDiff],
        resources: &dyn ResourceMapper,
    ) -> Option<SafeText<512>> {
        let first = diffs.first()?;
        let op = if first.old_text.is_some() || resources.map_existing(&first.path).is_ok() {
            FileChangeOperation::Updated
        } else {
            FileChangeOperation::Created
        };
        let mapped = map_diff_resource(&first.path, resources);
        let raw = file_action_label(op, &mapped);
        normalized_label_text::<512>("toolLabel", &raw).ok()
    }

    pub(super) fn open_tool_diffs(
        &mut self,
        tool_id: &str,
        row: &ExternalId,
        diffs: &[ToolDiff],
        resources: &dyn ResourceMapper,
        make_id: &impl Fn(&ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<Option<DiffSummary>, AdapterRuntimeError> {
        let mut primary_op = None;
        let mut total_add: Option<u64> = None;
        let mut total_del: Option<u64> = None;
        for (index, diff) in diffs.iter().enumerate() {
            if self.diffs.len() >= DIFFS_PER_TURN {
                break;
            }
            let key: ExternalId =
                RequiredText::new("externalItemId", format!("{}:diff:{index}", row.as_str()))
                    .map_err(|_| AdapterRuntimeError::Frame)?;
            let mapped = resources.map_existing(&diff.path);
            let existing_before = diff.old_text.is_none().then(|| {
                mapped
                    .as_ref()
                    .ok()
                    .and_then(|r| resources.read_diff_context(r))
            });
            let (old_text, op) = match (&diff.old_text, existing_before.flatten()) {
                (Some(old), _) => (old.clone(), FileChangeOperation::Updated),
                (None, Some(existing)) => (existing, FileChangeOperation::Updated),
                (None, None) if mapped.is_ok() => (String::new(), FileChangeOperation::Updated),
                (None, None) => (String::new(), FileChangeOperation::Created),
            };
            let counts = line_change_counts(&old_text, &diff.new_text);
            primary_op.get_or_insert(op);
            if let Some((a, d)) = counts {
                total_add = Some(total_add.unwrap_or(0).saturating_add(a));
                total_del = Some(total_del.unwrap_or(0).saturating_add(d));
            }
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
                old_text,
                new_text: diff.new_text.clone(),
                whole_file: diff.old_text.is_none(),
                operation: op,
                additions: counts.map(|(a, _)| a),
                deletions: counts.map(|(_, d)| d),
                resource,
                mapped: mapped.ok(),
                settled: false,
            });
        }
        Ok(primary_op.map(|operation| DiffSummary {
            operation,
            additions: total_add,
            deletions: total_del,
        }))
    }

    pub(super) fn settle_tool_diffs(
        &mut self,
        params: SettleDiffParams<'_>,
        resources: &dyn ResourceMapper,
        make_id: &impl Fn(&ExternalId) -> Result<AdapterIdentity, AdapterRuntimeError>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<Option<DiffSummary>, AdapterRuntimeError> {
        let SettleDiffParams {
            tool_id,
            succeeded,
            is_create,
            original_file,
        } = params;
        let matching_count = self
            .diffs
            .iter()
            .filter(|diff| diff.tool_id == tool_id && !diff.settled)
            .count();
        let mut primary_op = None;
        let mut total_add: Option<u64> = None;
        let mut total_del: Option<u64> = None;
        for diff in &mut self.diffs {
            if diff.tool_id != tool_id || diff.settled {
                continue;
            }
            diff.settled = true;
            if succeeded && is_create && matching_count == 1 && original_file.is_none() {
                diff.old_text.clear();
                diff.operation = FileChangeOperation::Created;
                let counts = line_change_counts(&diff.old_text, &diff.new_text);
                diff.additions = counts.map(|(a, _)| a);
                diff.deletions = counts.map(|(_, d)| d);
            } else if succeeded
                && matching_count == 1
                && let Some(orig) = original_file
                && orig.len() <= DIFF_SIDE_BYTES_MAX
            {
                if diff.whole_file {
                    diff.old_text = orig.to_owned();
                    diff.operation = FileChangeOperation::Updated;
                } else if !diff.old_text.is_empty()
                    && orig.len() > diff.old_text.len()
                    && orig.contains(&diff.old_text)
                {
                    let line = format!("{}\n", diff.old_text);
                    let removes_line = diff.new_text.is_empty()
                        && !diff.old_text.ends_with('\n')
                        && orig.contains(&line);
                    let removed = if removes_line { &line } else { &diff.old_text };
                    let updated = orig.replace(removed, &diff.new_text);
                    if updated.len() <= DIFF_SIDE_BYTES_MAX {
                        diff.old_text = orig.to_owned();
                        diff.new_text = updated;
                    }
                }
                let counts = line_change_counts(&diff.old_text, &diff.new_text);
                diff.additions = counts.map(|(a, _)| a);
                diff.deletions = counts.map(|(_, d)| d);
            }
            primary_op.get_or_insert(diff.operation);
            if let Some(a) = diff.additions {
                total_add = Some(total_add.unwrap_or(0).saturating_add(a));
            }
            if let Some(d) = diff.deletions {
                total_del = Some(total_del.unwrap_or(0).saturating_add(d));
            }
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
                    lifecycle: if succeeded {
                        ItemLifecycle::Completed
                    } else {
                        ItemLifecycle::Failed
                    },
                    tool_state: None,
                    payload: NormalizedPayload::file_summary_only(
                        facts,
                        succeeded && (over_side_cap || diff.mapped.is_some()),
                    ),
                });
            }
        }
        Ok(primary_op.map(|operation| DiffSummary {
            operation,
            additions: total_add,
            deletions: total_del,
        }))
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
                self.settle_tool_diffs(
                    SettleDiffParams {
                        tool_id: &tool_id,
                        succeeded,
                        is_create: false,
                        original_file: None,
                    },
                    resources,
                    make_id,
                    out,
                )?;
            }
        }
        self.clear();
        Ok(())
    }
}

pub(super) fn pending_file_change(
    spec: &ToolSpec,
    resources: &dyn ResourceMapper,
) -> Option<String> {
    let first = spec.diffs.first()?;
    let mapped = resources.map_existing(&first.path);
    let replaces_all = first.old_text.is_none() && spec.name != "NotebookEdit";
    let verb = match &mapped {
        _ if !replaces_all => "Edit",
        Ok(_) => "Overwrite",
        Err(UnavailableResourceReason::Missing) => "Create",
        Err(_) => "Write",
    };
    let target = match map_diff_resource(&first.path, resources) {
        SafeResourceLocation::Resource { resource } => {
            Some(resource.relative_path.as_str().to_owned())
        }
        SafeResourceLocation::Unavailable { .. } => {
            sanitize_permission_cwd(&first.path, &resources.lexical_roots())
        }
    };
    let mut text = format!("{verb} {}?", target.as_deref().unwrap_or("a file"));
    let before = mapped
        .ok()
        .filter(|_| replaces_all)
        .and_then(|file| resources.read_diff_context(&file));
    for diff in &spec.diffs {
        let old = diff.old_text.as_ref().or(before.as_ref());
        let old = old.map_or("", String::as_str);
        push_pending_change(&mut text, &diff.path, old, &diff.new_text);
    }
    Some(text)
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
            let rel = resource.relative_path.as_str();
            if rel.is_empty() { "file" } else { rel }
        }
        SafeResourceLocation::Unavailable { .. } => "file",
    };
    match operation {
        FileChangeOperation::Created => format!("Created {target}"),
        FileChangeOperation::Updated => format!("Edited {target}"),
        FileChangeOperation::Deleted => format!("Deleted {target}"),
    }
}

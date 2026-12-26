use sage_acp_protocol::{
    contract::SafeText,
    file_diff::{PairAdmission, admit_pair, line_change_counts},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef, UnavailableResourceReason,
    },
    lifecycle::ItemLifecycle,
};
use sage_core::limits::{DIFF_SIDE_BYTES_MAX, LIMITS};

use super::super::tools::{ToolDiff, ToolSpec};
use super::Turn;
use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, OrAdapterError, ResourceMapper, normalized_label_text,
    push_pending_change, sanitize_permission_cwd,
};

const DIFFS_PER_TURN: usize = LIMITS.wire.items_per_turn as usize;

#[derive(Debug)]
struct RecordedDiff {
    tool_id: String,
    external_key: ExternalId,
    path: String,
    old_text: String,
    new_text: String,
    whole_file: bool,
    change: DiffSummary,
    resource: SafeResourceLocation,
    settled: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DiffSummary {
    pub(super) operation: FileChangeOperation,
    pub(super) additions: Option<u64>,
    pub(super) deletions: Option<u64>,
}

impl DiffSummary {
    fn between(operation: FileChangeOperation, old: &str, new: &str) -> Self {
        let (additions, deletions) = line_change_counts(old, new).unzip();
        Self {
            operation,
            additions,
            deletions,
        }
    }

    fn with(self, next: Self) -> Self {
        let sum = |a: Option<u64>, b| a.zip(b).map(|(a, b)| a.saturating_add(b)).or(a).or(b);
        Self {
            operation: self.operation,
            additions: sum(self.additions, next.additions),
            deletions: sum(self.deletions, next.deletions),
        }
    }
}

impl RecordedDiff {
    fn facts(&self) -> Result<FileChangeFacts, AdapterRuntimeError> {
        let summary = self.change.operation.describe(&self.resource);
        Ok(FileChangeFacts {
            resource: self.resource.clone(),
            summary: SafeText::new("fileSummary", summary).or_frame()?,
            additions: self.change.additions,
            deletions: self.change.deletions,
            operation: self.change.operation,
        })
    }

    fn settle_whole_file(&mut self, created: bool, original: Option<&str>) {
        match original {
            Some(original) if original.len() > DIFF_SIDE_BYTES_MAX => return,
            Some(original) if self.whole_file => {
                original.clone_into(&mut self.old_text);
                self.change.operation = FileChangeOperation::Updated;
            }
            Some(original) => self.widen_to(original),
            None if created => {
                self.old_text.clear();
                self.change.operation = FileChangeOperation::Created;
            }
            None => return,
        }
        self.change = DiffSummary::between(self.change.operation, &self.old_text, &self.new_text);
    }

    fn widen_to(&mut self, original: &str) {
        if self.old_text.is_empty()
            || original.len() <= self.old_text.len()
            || !original.contains(&self.old_text)
        {
            return;
        }
        let line = format!("{}\n", self.old_text);
        let removes_line =
            self.new_text.is_empty() && !self.old_text.ends_with('\n') && original.contains(&line);
        let removed = if removes_line { &line } else { &self.old_text };
        let updated = original.replace(removed, &self.new_text);
        if updated.len() <= DIFF_SIDE_BYTES_MAX {
            original.clone_into(&mut self.old_text);
            self.new_text = updated;
        }
    }
}

pub(super) fn file_label(diff: &ToolDiff, resources: &dyn ResourceMapper) -> Option<SafeText<512>> {
    let known = diff.old_text.is_some() || resources.map_existing(&diff.path).is_ok();
    let operation = if known {
        FileChangeOperation::Updated
    } else {
        FileChangeOperation::Created
    };
    let label = operation.describe(&shown_resource(&diff.path, resources));
    normalized_label_text("toolLabel", &label).ok()
}

#[derive(Debug, Default)]
pub(super) struct DiffStore {
    diffs: Vec<RecordedDiff>,
    admitted_pairs: usize,
}

impl DiffStore {
    pub(super) fn has_for_tool(&self, tool_id: &str) -> bool {
        self.diffs.iter().any(|entry| entry.tool_id == tool_id)
    }

    pub(super) fn open_tool_diffs(
        &mut self,
        tool_id: &str,
        row: &ExternalId,
        diffs: &[ToolDiff],
        turn: &mut Turn<'_>,
    ) -> Result<Option<DiffSummary>, AdapterRuntimeError> {
        let mut total = None;
        let room = DIFFS_PER_TURN.saturating_sub(self.diffs.len());
        for (index, diff) in diffs.iter().enumerate().take(room) {
            let key = format!("{}:diff:{index}", row.as_str());
            let mapped = turn.resources.map_existing(&diff.path);
            let known = diff.old_text.is_some() || mapped.is_ok();
            let old_text = diff.old_text.clone().or_else(|| {
                let file = mapped.as_ref().ok()?;
                turn.resources.read_diff_context(file)
            });
            let old_text = old_text.unwrap_or_default();
            let operation = if known {
                FileChangeOperation::Updated
            } else {
                FileChangeOperation::Created
            };
            let opened = RecordedDiff {
                tool_id: tool_id.to_owned(),
                external_key: ExternalId::new("externalItemId", key).or_frame()?,
                path: diff.path.clone(),
                change: DiffSummary::between(operation, &old_text, &diff.new_text),
                old_text,
                new_text: diff.new_text.clone(),
                whole_file: diff.old_text.is_none(),
                resource: located(mapped),
                settled: false,
            };
            let payload = NormalizedPayload::file_summary_only(opened.facts()?, false);
            turn.item(
                &opened.external_key,
                ItemLifecycle::Streaming,
                None,
                payload,
            )?;
            total = Some(total.map_or(opened.change, |sum: DiffSummary| sum.with(opened.change)));
            self.diffs.push(opened);
        }
        Ok(total)
    }

    pub(super) fn settle_tool_diffs(
        &mut self,
        tool_id: &str,
        succeeded: bool,
        created: bool,
        original_file: Option<&str>,
        turn: &mut Turn<'_>,
    ) -> Result<Option<DiffSummary>, AdapterRuntimeError> {
        let open = |diff: &RecordedDiff| diff.tool_id == tool_id && !diff.settled;
        let only_one = self.diffs.iter().filter(|diff| open(diff)).count() == 1;
        let mut total = None;
        for diff in self.diffs.iter_mut().filter(|diff| open(diff)) {
            diff.settled = true;
            if succeeded && only_one {
                diff.settle_whole_file(created, original_file);
            }
            total = Some(total.map_or(diff.change, |sum: DiffSummary| sum.with(diff.change)));
            if succeeded
                && diff.resource.named().is_none()
                && let Ok(resource) = turn.resources.map_existing(&diff.path)
            {
                diff.resource = SafeResourceLocation::Resource { resource };
            }
            let facts = diff.facts()?;
            let mapped = succeeded && diff.resource.named().is_some();
            let too_big = [&diff.old_text, &diff.new_text]
                .iter()
                .any(|side| side.len() > DIFF_SIDE_BYTES_MAX);
            if mapped
                && !too_big
                && self.admitted_pairs < DIFFS_PER_TURN
                && let PairAdmission::Admitted {
                    old_bytes,
                    new_bytes,
                    digest,
                } = admit_pair(&diff.old_text, &diff.new_text)
            {
                self.admitted_pairs += 1;
                let sizes = (old_bytes as u64, new_bytes as u64);
                let payload = NormalizedPayload::file_admitted(facts, 0, sizes, digest);
                turn.item(&diff.external_key, ItemLifecycle::Completed, None, payload)?;
                turn.out.push(AdapterEvent::FilePair {
                    id: turn.item_id(&diff.external_key)?,
                    external_item_id: diff.external_key.clone(),
                    old_text: diff.old_text.clone(),
                    new_text: diff.new_text.clone(),
                });
                continue;
            }
            let lifecycle = if succeeded {
                ItemLifecycle::Completed
            } else {
                ItemLifecycle::Failed
            };
            let truncated = succeeded && (too_big || mapped);
            let payload = NormalizedPayload::file_summary_only(facts, truncated);
            turn.item(&diff.external_key, lifecycle, None, payload)?;
        }
        Ok(total)
    }

    pub(super) fn settle_open(
        &mut self,
        succeeded: bool,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        while let Some(open) = self.diffs.iter().find(|diff| !diff.settled) {
            let tool_id = open.tool_id.clone();
            self.settle_tool_diffs(&tool_id, succeeded, false, None, turn)?;
        }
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
    let target = match shown_resource(&first.path, resources) {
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

pub(super) fn shown_resource(path: &str, resources: &dyn ResourceMapper) -> SafeResourceLocation {
    let missing = UnavailableResourceReason::Missing;
    located(match resources.map_existing(path) {
        Err(reason) if reason == missing => resources.map_missing_display(path).ok_or(missing),
        found => found,
    })
}

fn located(found: Result<SafeResourceRef, UnavailableResourceReason>) -> SafeResourceLocation {
    found.map_or_else(SafeResourceLocation::unavailable, |resource| {
        SafeResourceLocation::Resource { resource }
    })
}

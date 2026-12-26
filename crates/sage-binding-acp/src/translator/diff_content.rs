use serde_json::Value;

use sage_acp_core::{MessageFields, sanitized_command_output};
use sage_acp_protocol::{
    contract::SafeText,
    file_diff::line_change_counts,
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
    },
    lifecycle::{ItemLifecycle, ToolState},
};

use super::decode::string;
use super::diff_records::{DiffFacts, DiffObservation};
use super::events::item_key;
use super::tool_snapshots::unwrap_command_envelope;
use super::{
    AdapterEvent, Fields, MAX_EVENTS_PER_FRAME, ResourceMapper, StandardAcpTranslator,
    TranslationError,
};

pub(super) struct ToolFrame<'a, R> {
    pub(super) id: &'a ExternalId,
    pub(super) update: &'a Fields,
    pub(super) resources: &'a R,
    pub(super) state: ToolState,
    pub(super) late: bool,
}

#[derive(Default)]
pub(super) struct ContentOutcome {
    pub(super) events: Vec<AdapterEvent>,
    pub(super) terminal_output: Option<String>,
    pub(super) observed: Vec<(String, DiffObservation)>,
}

impl ContentOutcome {
    pub(super) fn first_operation(&self) -> Option<FileChangeOperation> {
        self.observed.first().map(|(_, seen)| seen.facts.operation)
    }
}

impl StandardAcpTranslator {
    pub(super) fn content_events(
        &self,
        frame: &ToolFrame<'_, impl ResourceMapper>,
    ) -> Result<ContentOutcome, TranslationError> {
        let mut sink = ContentOutcome::default();
        let content = frame.update.list("content").into_iter().flatten();
        for (index, entry) in content.take(MAX_EVENTS_PER_FRAME).enumerate() {
            match entry.text("type") {
                Some("diff") => self.diff_events(frame, index, entry, &mut sink)?,
                Some("terminal") => {
                    if let Some(output) = entry.text("output") {
                        let (_, output) = unwrap_command_envelope(output);
                        sink.terminal_output = Some(sanitized_command_output(output)?);
                    }
                }
                _ => {}
            }
        }
        Ok(sink)
    }

    pub(super) fn diff_events(
        &self,
        frame: &ToolFrame<'_, impl ResourceMapper>,
        index: usize,
        entry: &Value,
        sink: &mut ContentOutcome,
    ) -> Result<(), TranslationError> {
        let path = string(entry, "path")?;
        let (old_text, operation) = match entry.get("oldText") {
            None | Some(Value::Null) => ("", FileChangeOperation::Created),
            Some(_) => (string(entry, "oldText")?, FileChangeOperation::Updated),
        };
        let new_text = string(entry, "newText")?;
        let external_key = item_key(format!("{}:diff:{index}", frame.id.as_str()))?;
        let record = self.turn.diffs.get(external_key.as_str());
        if record.is_some_and(|record| record.settled) {
            return Ok(());
        }
        let moved = record.filter(|record| record.bound_path != path);
        let mapped = match moved {
            Some(record) => Err(record.reason),
            None => frame.resources.map_existing(path),
        };
        let counts = line_change_counts(old_text, new_text);
        let facts = DiffFacts {
            native_path: path.to_owned(),
            additions: counts.map(|(additions, _)| additions),
            deletions: counts.map(|(_, deletions)| deletions),
            operation,
            unavailable: mapped.as_ref().err().copied(),
        };
        let frozen = record.and_then(|record| record.frozen.clone());
        let streamed = !frame.state.is_terminal()
            && (old_text.is_empty() || !new_text.is_empty())
            && (moved.is_none() || frozen.is_none())
            && record.and_then(|record| record.streamed.as_ref()) != Some(&facts);
        let mut shown = None;
        if streamed {
            let resource = match frozen.map_or(mapped, Ok) {
                Ok(resource) => SafeResourceLocation::Resource { resource },
                Err(reason) => {
                    let first = record.and_then(|record| record.frozen_reason);
                    SafeResourceLocation::unavailable(first.unwrap_or(reason))
                }
            };
            shown = Some(resource.clone());
            let facts = FileChangeFacts {
                summary: SafeText::new("fileSummary", operation.describe(&resource))?,
                resource,
                additions: facts.additions,
                deletions: facts.deletions,
                operation,
            };
            sink.events.push(AdapterEvent::item(
                external_key.clone(),
                ItemLifecycle::Streaming,
                NormalizedPayload::file_summary_only(facts, false),
            ));
        }
        let observation = DiffObservation {
            facts,
            old_text: old_text.to_owned(),
            new_text: new_text.to_owned(),
            late: frame.late,
            shown,
        };
        sink.observed
            .push((external_key.as_str().to_owned(), observation));
        Ok(())
    }
}

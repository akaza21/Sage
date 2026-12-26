use sage_acp_protocol::{
    contract::SafeText,
    file_diff::{PairAdmission, admit_pair},
    intent::{
        FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef, UnavailableResourceReason,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::{DIFF_SIDE_BYTES_MAX, DIFFS_PER_TURN};

use super::events::item_key;
use super::{
    AdapterEvent, MAX_EVENTS_PER_FRAME, ResourceMapper, StandardAcpTranslator, TranslationError,
};

struct Settlement {
    key: String,
    event: AdapterEvent,
    pair: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffFacts {
    pub(super) native_path: String,
    pub(super) additions: Option<u64>,
    pub(super) deletions: Option<u64>,
    pub(super) operation: FileChangeOperation,
    pub(super) unavailable: Option<UnavailableResourceReason>,
}

pub(super) struct DiffObservation {
    pub(super) facts: DiffFacts,
    pub(super) old_text: String,
    pub(super) new_text: String,
    pub(super) late: bool,
    pub(super) shown: Option<SafeResourceLocation>,
}

#[derive(Debug, Clone)]
pub(super) struct DiffRecord {
    pub(super) tool_id: String,
    pub(super) bound_path: String,
    facts: DiffFacts,
    old_text: String,
    new_text: String,
    pub(super) reason: UnavailableResourceReason,
    oversized: bool,
    retained: bool,
    pub(super) settled: bool,
    pub(super) streamed: Option<DiffFacts>,
    pub(super) frozen: Option<SafeResourceRef>,
    pub(super) frozen_reason: Option<UnavailableResourceReason>,
}

impl DiffRecord {
    fn poisoned(&self) -> bool {
        self.bound_path != self.facts.native_path
    }

    fn settlement(
        &self,
        key: &str,
        promotable: bool,
        resources: Option<&dyn ResourceMapper>,
    ) -> Result<Settlement, TranslationError> {
        let mapped = resources.map(|mapper| mapper.map_existing(&self.bound_path));
        let deleted = promotable
            && !self.poisoned()
            && self.frozen.is_none()
            && !self.old_text.is_empty()
            && self.new_text.is_empty()
            && matches!(mapped, Some(Err(UnavailableResourceReason::Missing)));
        let resolved = match &self.frozen {
            Some(resource) => Some(resource.clone()),
            None if self.poisoned() => None,
            None => mapped.and_then(Result::ok),
        };
        let admits = self.retained && !self.oversized && promotable && resolved.is_some();
        let pair = admits.then(|| admit_pair(&self.old_text, &self.new_text));
        let truncated = promotable && resolved.is_some();
        let display = resources
            .filter(|_| deleted)
            .and_then(|mapper| mapper.map_missing_display(&self.bound_path));
        let resource = match (resolved, display) {
            (Some(resource), _) => SafeResourceLocation::Resource { resource },
            (None, Some(display)) => SafeResourceLocation::unavailable_with_display(
                UnavailableResourceReason::Missing,
                display,
            ),
            (None, None) => {
                SafeResourceLocation::unavailable(self.frozen_reason.unwrap_or(self.reason))
            }
        };
        let operation = if deleted {
            FileChangeOperation::Deleted
        } else {
            self.facts.operation
        };
        let facts = FileChangeFacts {
            summary: SafeText::new("fileSummary", operation.describe(&resource))?,
            resource,
            additions: self.facts.additions,
            deletions: self.facts.deletions,
            operation,
        };
        let lifecycle = if promotable {
            ItemLifecycle::Completed
        } else {
            ItemLifecycle::Failed
        };
        let (payload, pair) = match pair {
            Some(PairAdmission::Admitted {
                old_bytes,
                new_bytes,
                digest,
            }) => {
                let bytes = (old_bytes as u64, new_bytes as u64);
                (
                    NormalizedPayload::file_admitted(facts, 0, bytes, digest),
                    true,
                )
            }
            _ => (
                NormalizedPayload::file_summary_only(facts, truncated),
                false,
            ),
        };
        Ok(Settlement {
            key: key.to_owned(),
            event: AdapterEvent::item(item_key(key)?, lifecycle, payload),
            pair,
        })
    }
}

impl StandardAcpTranslator {
    pub(super) fn record_diffs(
        &mut self,
        tool_id: &str,
        observed: Vec<(String, DiffObservation)>,
    ) -> bool {
        let mut changed = false;
        for (external_key, seen) in observed {
            let retained = self
                .turn
                .diffs
                .values()
                .filter(|diff| diff.retained)
                .count();
            let record = self.turn.diffs.entry(external_key).or_insert_with(|| {
                changed = true;
                DiffRecord {
                    tool_id: tool_id.to_owned(),
                    bound_path: seen.facts.native_path.clone(),
                    facts: seen.facts.clone(),
                    old_text: String::new(),
                    new_text: String::new(),
                    reason: UnavailableResourceReason::Unsupported,
                    oversized: false,
                    retained: !seen.late && retained < DIFFS_PER_TURN as usize,
                    settled: false,
                    streamed: None,
                    frozen: None,
                    frozen_reason: None,
                }
            });
            if record.settled {
                continue;
            }
            changed |= record.facts != seen.facts
                || record.old_text != seen.old_text
                || record.new_text != seen.new_text;
            record.reason = seen.facts.unavailable.unwrap_or(record.reason);
            record.facts = seen.facts;
            record.oversized = seen.old_text.len().max(seen.new_text.len()) > DIFF_SIDE_BYTES_MAX;
            record.retained &= !record.poisoned();
            (record.old_text, record.new_text) = if record.retained && !record.oversized {
                (seen.old_text, seen.new_text)
            } else {
                Default::default()
            };
            if let Some(shown) = seen.shown {
                record.streamed = Some(record.facts.clone());
                match shown {
                    SafeResourceLocation::Resource { resource } => {
                        record.frozen.get_or_insert(resource);
                    }
                    SafeResourceLocation::Unavailable { reason, .. } => {
                        record.frozen_reason.get_or_insert(reason);
                    }
                }
            }
        }
        changed
    }

    pub(super) fn settle_diffs(
        &mut self,
        tool_id: &str,
        state: ToolState,
        resources: Option<&dyn ResourceMapper>,
        events: &mut Vec<AdapterEvent>,
    ) -> Result<(), TranslationError> {
        if state.is_terminal() {
            let promotable = state == ToolState::Completed;
            let settled = self.settlements(Some(tool_id), promotable, resources)?;
            self.settle(settled, MAX_EVENTS_PER_FRAME, events)?;
        }
        Ok(())
    }

    pub(super) fn drain_diffs(
        &mut self,
        promotable: bool,
        limit: usize,
        events: &mut Vec<AdapterEvent>,
    ) -> Result<(), TranslationError> {
        let settled = self.settlements(None, promotable, None)?;
        let carried = std::mem::take(&mut self.turn.carry);
        let slots: usize = settled.iter().map(|diff| 1 + usize::from(diff.pair)).sum();
        let budget = if carried.len() + slots > limit.saturating_sub(events.len()) {
            limit.saturating_sub(1)
        } else {
            limit
        };
        let room = budget.saturating_sub(events.len()).min(carried.len());
        let mut omitted = carried.len() - room;
        events.extend(carried.into_iter().take(room));
        omitted += self.settle(settled, budget, events)?;
        if omitted > 0 {
            let summary =
                format!("{omitted} file change records could not be delivered in this turn");
            events.push(self.unsupported("fileChangeOverflow", &summary)?);
        }
        Ok(())
    }

    fn settlements(
        &self,
        tool_id: Option<&str>,
        promotable: bool,
        resources: Option<&dyn ResourceMapper>,
    ) -> Result<Vec<Settlement>, TranslationError> {
        self.turn
            .diffs
            .iter()
            .filter(|(_, diff)| !diff.settled && tool_id.is_none_or(|id| diff.tool_id == id))
            .map(|(key, diff)| diff.settlement(key, promotable, resources))
            .collect()
    }

    fn settle(
        &mut self,
        settled: Vec<Settlement>,
        limit: usize,
        events: &mut Vec<AdapterEvent>,
    ) -> Result<usize, TranslationError> {
        let mut omitted = 0;
        for Settlement { key, event, pair } in settled {
            if omitted > 0 || events.len() + 1 + usize::from(pair) > limit {
                omitted += 1;
                continue;
            }
            events.push(event);
            let external_key = item_key(key.as_str())?;
            if let Some(record) = self.turn.diffs.get_mut(&key) {
                record.settled = true;
                let old_text = std::mem::take(&mut record.old_text);
                let new_text = std::mem::take(&mut record.new_text);
                if pair {
                    events.push(AdapterEvent::FilePair {
                        external_key,
                        old_text,
                        new_text,
                    });
                }
            }
        }
        Ok(omitted)
    }
}

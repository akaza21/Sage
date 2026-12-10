use sage_acp_core::PayloadWriter;
pub(super) use sage_acp_core::{PayloadMeasurement, hex};
use sage_acp_protocol::intent::{NormalizedPayload, SafeResourceLocation};
use sage_acp_store::EncodedItemPayload;
use sage_core::limits::LIMITS;

use super::{
    error::AdapterPumpError,
    events::DurableAdapterEvent,
    payload_degrade::{encode_observation_or_degrade, measure_observation_or_degrade},
};

#[cfg(test)]
std::thread_local! {
    static PAYLOAD_HASH_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_payload_hash_count() {
    PAYLOAD_HASH_COUNT.with(|c| c.set(0));
}

#[cfg(test)]
pub(super) fn payload_hash_count() -> usize {
    PAYLOAD_HASH_COUNT.with(std::cell::Cell::get)
}

fn finish(writer: PayloadWriter) -> Result<(Option<String>, PayloadMeasurement), AdapterPumpError> {
    writer.finish().ok_or(AdapterPumpError::BatchCapacity)
}

fn loc_bytes(loc: &SafeResourceLocation) -> usize {
    match loc {
        SafeResourceLocation::Resource { resource: r } => {
            40 + r.root_id.as_str().len() + r.relative_path.as_str().len()
        }
        SafeResourceLocation::Unavailable {
            label,
            display_resource: d,
            ..
        } => {
            40 + label.as_str().len()
                + d.as_ref().map_or(0, |r| {
                    32 + r.root_id.as_str().len() + r.relative_path.as_str().len()
                })
        }
    }
}

pub(super) fn payload_estimate_bytes(
    payload: &NormalizedPayload,
) -> Result<usize, AdapterPumpError> {
    let bytes = match payload {
        NormalizedPayload::Text { text } => 37 + text.as_str().len(),
        NormalizedPayload::UserPrompt { text } => 43 + text.as_str().len(),
        NormalizedPayload::ThoughtSummary { summary } => 50 + summary.as_str().len(),
        NormalizedPayload::Plan { summary } => 40 + summary.as_str().len(),
        NormalizedPayload::CompactionNotice => 27,
        NormalizedPayload::ExtensionMessage {
            label,
            text,
            details,
        } => {
            64 + label.as_str().len()
                + text.as_str().len()
                + details.as_ref().map_or(0, |d| d.as_str().len())
        }
        NormalizedPayload::PlanEntries { entries } => {
            47 + entries
                .as_slice()
                .iter()
                .map(|e| 26 + e.label.as_str().len())
                .sum::<usize>()
        }
        NormalizedPayload::ToolCall {
            label,
            input_summary: inp,
            output_summary: out,
            locations,
            execution: ex,
            ..
        } => {
            96 + label.as_str().len()
                + inp.as_ref().map_or(0, |s| s.as_str().len())
                + out.as_ref().map_or(0, |s| s.as_str().len())
                + locations.as_slice().iter().map(loc_bytes).sum::<usize>()
                + ex.cwd.as_ref().map_or(0, loc_bytes)
                + ex.output_tail.as_ref().map_or(0, |t| t.as_str().len())
                + ex.output_head.as_ref().map_or(0, |h| h.as_str().len() + 16)
                + ex.output_spill.as_ref().map_or(0, |_| 144)
                + usize::from(ex.output_total_bytes.is_some()) * 96
                + ex.mcp_server.as_ref().map_or(0, |s| s.as_str().len())
                + ex.progress.as_ref().map_or(0, |p| p.as_str().len())
        }
        NormalizedPayload::FileChangeDiff {
            resource,
            summary,
            content_digest,
            ..
        } => 120 + loc_bytes(resource) + summary.as_str().len() + content_digest.len(),
        NormalizedPayload::Image { data, .. } => 72 + data.as_str().len(),
        NormalizedPayload::Usage { .. } => 61,
        NormalizedPayload::PermissionRequest {
            summary, reason, ..
        } => 60 + summary.as_str().len() + reason.as_ref().map_or(0, |r| r.as_str().len()),
        NormalizedPayload::Error { code, message, .. } => {
            64 + code.as_str().len() + message.as_str().len()
        }
        NormalizedPayload::Unsupported {
            external_kind,
            summary,
        } => 65 + external_kind.as_str().len() + summary.as_str().len(),
        NormalizedPayload::Collaboration {
            label,
            message,
            receiver_labels,
            operation,
            agent_key,
            agent_keys,
            agent_states,
            model,
            reasoning_effort,
        } => {
            110 + label.as_str().len()
                + message.as_ref().map_or(0, |m| m.as_str().len())
                + operation.as_ref().map_or(0, |o| o.as_str().len())
                + agent_key.as_ref().map_or(0, |k| k.as_str().len())
                + model.as_ref().map_or(0, |m| m.as_str().len())
                + reasoning_effort.as_ref().map_or(0, |e| e.as_str().len())
                + receiver_labels
                    .as_slice()
                    .iter()
                    .map(|r| r.as_str().len() + 3)
                    .sum::<usize>()
                + agent_keys
                    .as_slice()
                    .iter()
                    .map(|k| k.as_str().len() + 3)
                    .sum::<usize>()
                + agent_states
                    .as_slice()
                    .iter()
                    .map(|(k, s)| k.as_str().len() + s.as_str().len() + 6)
                    .sum::<usize>()
        }
    };
    if bytes > LIMITS.wire.normalized_item_bytes as usize {
        return Err(AdapterPumpError::BatchCapacity);
    }
    Ok(bytes)
}

pub(super) fn payload_measure(
    payload: &NormalizedPayload,
) -> Result<PayloadMeasurement, AdapterPumpError> {
    #[cfg(test)]
    PAYLOAD_HASH_COUNT.with(|c| c.set(c.get().saturating_add(1)));
    let mut writer = PayloadWriter::new(LIMITS.wire.normalized_item_bytes as usize, false);
    serde_json::to_writer(&mut writer, payload).map_err(|_| AdapterPumpError::BatchCapacity)?;
    finish(writer).map(|(_, measurement)| measurement)
}

pub(super) fn payload_encode(
    payload: &NormalizedPayload,
) -> Result<EncodedItemPayload, AdapterPumpError> {
    #[cfg(test)]
    PAYLOAD_HASH_COUNT.with(|c| c.set(c.get().saturating_add(1)));
    EncodedItemPayload::encode(payload).map_err(|_| AdapterPumpError::BatchCapacity)
}

pub(super) fn finalize_event_payload(
    event: &mut DurableAdapterEvent,
) -> Result<Option<usize>, AdapterPumpError> {
    let (payload, digest): (&mut NormalizedPayload, &mut String) = match event {
        DurableAdapterEvent::Item {
            payload,
            payload_digest,
            encoded_payload,
            ..
        } => {
            if let Some(encoded) = encoded_payload {
                return Ok(Some(encoded.len()));
            }
            if !payload_digest.is_empty() {
                return Ok(None);
            }
            let encoded = encode_observation_or_degrade(payload)?;
            *payload_digest = encoded.digest().to_owned();
            let bytes = encoded.len();
            *encoded_payload = Some(encoded);
            return Ok(Some(bytes));
        }
        DurableAdapterEvent::ChildThreadItem {
            payload,
            payload_digest,
            ..
        }
        | DurableAdapterEvent::ChildLiveItem {
            payload,
            payload_digest,
            ..
        }
        | DurableAdapterEvent::RuntimePayload {
            payload,
            payload_digest,
            ..
        } => (payload, payload_digest),
        DurableAdapterEvent::ActivityItem(a) => (&mut a.payload, &mut a.payload_digest),
        _ => return Ok(None),
    };
    if !digest.is_empty() {
        return Ok(None);
    }
    let measured = measure_observation_or_degrade(payload)?;
    *digest = measured.digest;
    Ok(Some(measured.bytes))
}

#[cfg(any(test, feature = "fixture"))]
pub fn normalized_payload_bytes(payload: &NormalizedPayload) -> Result<usize, AdapterPumpError> {
    payload_measure(payload).map(|m| m.bytes)
}

pub(super) fn payload_json(
    payload: &NormalizedPayload,
) -> Result<(String, PayloadMeasurement), AdapterPumpError> {
    let mut writer = PayloadWriter::new(LIMITS.wire.permission_payload_bytes as usize, true);
    serde_json::to_writer(&mut writer, payload).map_err(|_| AdapterPumpError::BatchCapacity)?;
    let (json, measurement) = finish(writer)?;
    Ok((json.ok_or(AdapterPumpError::BatchCapacity)?, measurement))
}

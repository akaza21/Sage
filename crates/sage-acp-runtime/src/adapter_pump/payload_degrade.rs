use sage_acp_core::PayloadMeasurement;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{NormalizedPayload, ToolExecution},
};
use sage_acp_store::EncodedItemPayload;

use super::{
    error::AdapterPumpError,
    payload::{payload_encode, payload_estimate_bytes, payload_measure},
};

const TRUNCATED_MARKER: &str = "\n… [truncated to fit 256 KiB item limit]";
const OVERSIZED_TOOL_OUTPUT_NOTICE: &str = "Tool output exceeded 256 KiB item limit; omitted";

/// Fast-path fits an observation payload within the 256 KiB normalized item
/// cap. Normal payloads only run the cheap estimator; oversized observation
/// payloads degrade cleanly in place instead of failing with `BatchCapacity`.
/// Control-plane `PermissionRequest` payloads remain strictly fail-closed.
pub(super) fn fit_observation_payload(
    payload: NormalizedPayload,
) -> Result<(NormalizedPayload, Option<EncodedItemPayload>, usize), AdapterPumpError> {
    if matches!(payload, NormalizedPayload::PermissionRequest { .. }) {
        let estimated = payload_estimate_bytes(&payload)?;
        return Ok((payload, None, estimated));
    }
    if let Ok(estimated) = payload_estimate_bytes(&payload) {
        return Ok((payload, None, estimated));
    }
    let (degraded, encoded) = degrade_observation_payload(payload)?;
    let bytes = encoded.len();
    Ok((degraded, Some(encoded), bytes))
}

pub(super) fn fit_observation_meta(
    payload: NormalizedPayload,
) -> Result<(NormalizedPayload, String, usize, Option<usize>), AdapterPumpError> {
    let (payload, encoded, payload_bytes) = fit_observation_payload(payload)?;
    let (digest, exact) = match encoded {
        Some(e) => (e.digest().to_owned(), Some(e.len())),
        None => (String::new(), None),
    };
    Ok((payload, digest, payload_bytes, exact))
}

/// Encodes an observation payload; if JSON escaping pushes it over 256 KiB,
/// degrades `*payload` in place and returns the verified encoded payload.
pub(super) fn encode_observation_or_degrade(
    payload: &mut NormalizedPayload,
) -> Result<EncodedItemPayload, AdapterPumpError> {
    if let Ok(encoded) = payload_encode(payload) {
        return Ok(encoded);
    }
    if matches!(payload, NormalizedPayload::PermissionRequest { .. }) {
        return Err(AdapterPumpError::BatchCapacity);
    }
    let owned = std::mem::replace(payload, NormalizedPayload::CompactionNotice);
    let (degraded, encoded) = degrade_observation_payload(owned)?;
    *payload = degraded;
    Ok(encoded)
}

/// Measures an observation payload; if JSON escaping pushes it over 256 KiB,
/// degrades `*payload` in place and returns its verified measurement.
pub(super) fn measure_observation_or_degrade(
    payload: &mut NormalizedPayload,
) -> Result<PayloadMeasurement, AdapterPumpError> {
    if let Ok(measurement) = payload_measure(payload) {
        return Ok(measurement);
    }
    if matches!(payload, NormalizedPayload::PermissionRequest { .. }) {
        return Err(AdapterPumpError::BatchCapacity);
    }
    let owned = std::mem::replace(payload, NormalizedPayload::CompactionNotice);
    let (degraded, encoded) = degrade_observation_payload(owned)?;
    let measurement = PayloadMeasurement {
        digest: encoded.digest().to_owned(),
        bytes: encoded.len(),
    };
    *payload = degraded;
    Ok(measurement)
}

fn degrade_observation_payload(
    payload: NormalizedPayload,
) -> Result<(NormalizedPayload, EncodedItemPayload), AdapterPumpError> {
    match payload {
        NormalizedPayload::ToolCall {
            category,
            label,
            input_summary,
            output_summary,
            locations,
            command_activity,
            execution,
        } => degrade_tool_call(
            category,
            label,
            input_summary,
            output_summary,
            locations,
            command_activity,
            execution,
        ),
        NormalizedPayload::Text { text, phase } => {
            degrade_single_text(text.as_str(), |clipped| NormalizedPayload::Text {
                text: clipped,
                phase,
            })
        }
        NormalizedPayload::UserPrompt { text } => degrade_single_text(text.as_str(), |clipped| {
            NormalizedPayload::UserPrompt { text: clipped }
        }),
        NormalizedPayload::ThoughtSummary {
            summary,
            duration_ms,
            estimated_tokens,
        } => degrade_single_text(summary.as_str(), |clipped| {
            NormalizedPayload::ThoughtSummary {
                summary: clipped,
                duration_ms,
                estimated_tokens,
            }
        }),
        NormalizedPayload::Plan { summary } => degrade_single_text(summary.as_str(), |clipped| {
            NormalizedPayload::Plan { summary: clipped }
        }),
        NormalizedPayload::ExtensionMessage {
            label,
            text,
            details: _,
        } => {
            for cap in [8_192_usize, 2_048, 512] {
                let candidate = NormalizedPayload::ExtensionMessage {
                    label: clip_safe_text("label", label.as_str(), 128)?,
                    text: clip_safe_text("text", text.as_str(), cap)?,
                    details: None,
                };
                if let Ok(encoded) = try_encode(&candidate) {
                    return Ok((candidate, encoded));
                }
            }
            unsupported_fallback(
                "oversizedExtension",
                "Extension message exceeded 256 KiB limit",
            )
        }
        NormalizedPayload::PlanEntries { entries } => {
            for count in [32_usize, 8, 1] {
                let kept: Vec<_> = entries.as_slice().iter().take(count).cloned().collect();
                if let Ok(bounded) = BoundedVec::new("entries", kept) {
                    let candidate = NormalizedPayload::PlanEntries { entries: bounded };
                    if let Ok(encoded) = try_encode(&candidate) {
                        return Ok((candidate, encoded));
                    }
                }
            }
            unsupported_fallback("oversizedPlan", "Plan entries exceeded 256 KiB limit")
        }
        NormalizedPayload::FileChangeDiff {
            resource,
            summary,
            additions,
            deletions,
            truncated,
            snapshot_revision,
            old_bytes,
            new_bytes,
            content_digest,
            pair_available,
            operation,
            by_command,
        } => {
            for cap in [4_096_usize, 512, 128] {
                let candidate = NormalizedPayload::FileChangeDiff {
                    resource: resource.clone(),
                    summary: clip_safe_text("summary", summary.as_str(), cap)?,
                    additions,
                    deletions,
                    truncated: true,
                    snapshot_revision,
                    old_bytes,
                    new_bytes,
                    content_digest: content_digest.clone(),
                    pair_available,
                    operation,
                    by_command,
                };
                if let Ok(encoded) = try_encode(&candidate) {
                    return Ok((candidate, encoded));
                }
            }
            if pair_available || truncated {
                return Err(AdapterPumpError::BatchCapacity);
            }
            unsupported_fallback(
                "oversizedDiff",
                "File change metadata exceeded 256 KiB limit",
            )
        }
        NormalizedPayload::Collaboration {
            label,
            message,
            receiver_labels,
            operation,
            agent_key,
            agent_keys,
            agent_states: _,
            model,
            reasoning_effort,
        } => {
            for (msg_cap, keep_receivers) in [(4_096_usize, true), (512, false), (0, false)] {
                let candidate = NormalizedPayload::Collaboration {
                    label: clip_safe_text("label", label.as_str(), 256)?,
                    message: if msg_cap > 0 {
                        message
                            .as_ref()
                            .map(|m| clip_safe_text("message", m.as_str(), msg_cap))
                            .transpose()?
                    } else {
                        None
                    },
                    receiver_labels: if keep_receivers {
                        receiver_labels.clone()
                    } else {
                        BoundedVec::default()
                    },
                    operation: operation.clone(),
                    agent_key: agent_key.clone(),
                    agent_keys: if keep_receivers {
                        agent_keys.clone()
                    } else {
                        BoundedVec::default()
                    },
                    agent_states: BoundedVec::default(),
                    model: model.clone(),
                    reasoning_effort: reasoning_effort.clone(),
                };
                if let Ok(encoded) = try_encode(&candidate) {
                    return Ok((candidate, encoded));
                }
            }
            Err(AdapterPumpError::BatchCapacity)
        }
        NormalizedPayload::Error {
            kind,
            code,
            message,
            retryable,
            reason,
        } => {
            for cap in [4_096_usize, 1_024, 256] {
                let candidate = NormalizedPayload::Error {
                    kind,
                    code: clip_safe_text("code", code.as_str(), 128)?,
                    message: clip_safe_text("message", message.as_str(), cap)?,
                    retryable,
                    reason: reason.clone(),
                };
                if let Ok(encoded) = try_encode(&candidate) {
                    return Ok((candidate, encoded));
                }
            }
            unsupported_fallback("oversizedError", "Error payload exceeded 256 KiB limit")
        }
        NormalizedPayload::Image { .. } => unsupported_fallback(
            "oversizedImage",
            "Image exceeded 256 KiB item limit; omitted",
        ),
        NormalizedPayload::Unsupported {
            external_kind,
            summary,
        } => {
            let candidate = NormalizedPayload::Unsupported {
                external_kind: clip_safe_text("externalKind", external_kind.as_str(), 128)?,
                summary: clip_safe_text("summary", summary.as_str(), 2_048)?,
            };
            let encoded = try_encode(&candidate)?;
            Ok((candidate, encoded))
        }
        NormalizedPayload::Usage { .. }
        | NormalizedPayload::CompactionNotice
        | NormalizedPayload::PermissionRequest { .. } => Err(AdapterPumpError::BatchCapacity),
    }
}

fn degrade_tool_call(
    category: sage_acp_protocol::intent::ToolCategory,
    label: SafeText<512>,
    input_summary: Option<SafeText<65536>>,
    output_summary: Option<SafeText<65536>>,
    locations: BoundedVec<
        sage_acp_protocol::intent::SafeResourceLocation,
        { sage_core::limits::COMMAND_RESOURCE_LIMIT },
    >,
    command_activity: sage_acp_protocol::declared_test::CommandActivity,
    execution: ToolExecution,
) -> Result<(NormalizedPayload, EncodedItemPayload), AdapterPumpError> {
    for (io_cap, keep_locations, keep_progress) in
        [(16_384_usize, true, true), (4_096, false, false)]
    {
        let mut trimmed_exec = execution.clone();
        trimmed_exec.output_tail = None;
        trimmed_exec.output_head = None;
        trimmed_exec.output_truncated = true;
        if !keep_progress {
            trimmed_exec.progress = None;
            trimmed_exec.cwd = None;
        }
        let candidate = NormalizedPayload::ToolCall {
            category,
            label: label.clone(),
            input_summary: input_summary
                .as_ref()
                .map(|s| clip_safe_text("inputSummary", s.as_str(), io_cap))
                .transpose()?,
            output_summary: output_summary
                .as_ref()
                .map(|s| clip_safe_text("outputSummary", s.as_str(), io_cap))
                .transpose()?,
            locations: if keep_locations {
                locations.clone()
            } else {
                BoundedVec::default()
            },
            command_activity,
            execution: trimmed_exec,
        };
        if let Ok(encoded) = try_encode(&candidate) {
            return Ok((candidate, encoded));
        }
    }
    let minimal = NormalizedPayload::ToolCall {
        category,
        label: clip_safe_text("label", label.as_str(), 128)?,
        input_summary: None,
        output_summary: Some(
            SafeText::new("outputSummary", OVERSIZED_TOOL_OUTPUT_NOTICE)
                .map_err(|_| AdapterPumpError::BatchCapacity)?,
        ),
        locations: BoundedVec::default(),
        command_activity,
        execution: ToolExecution {
            exit_code: execution.exit_code,
            output_truncated: true,
            task_lifecycle: execution.task_lifecycle,
            ..ToolExecution::default()
        },
    };
    let encoded = try_encode(&minimal)?;
    Ok((minimal, encoded))
}

fn degrade_single_text<F>(
    raw: &str,
    build: F,
) -> Result<(NormalizedPayload, EncodedItemPayload), AdapterPumpError>
where
    F: Fn(SafeText<262144>) -> NormalizedPayload,
{
    for cap in [128_000_usize, 32_000, 8_192, 1_024] {
        let clipped = clip_safe_text("text", raw, cap)?;
        let candidate = build(clipped);
        if let Ok(encoded) = try_encode(&candidate) {
            return Ok((candidate, encoded));
        }
    }
    unsupported_fallback("oversizedText", "Text item exceeded 256 KiB item limit")
}

fn unsupported_fallback(
    kind: &str,
    summary: &str,
) -> Result<(NormalizedPayload, EncodedItemPayload), AdapterPumpError> {
    let payload = NormalizedPayload::Unsupported {
        external_kind: SafeText::new("externalKind", kind)
            .map_err(|_| AdapterPumpError::BatchCapacity)?,
        summary: SafeText::new("summary", summary).map_err(|_| AdapterPumpError::BatchCapacity)?,
    };
    let encoded = try_encode(&payload)?;
    Ok((payload, encoded))
}

fn try_encode(payload: &NormalizedPayload) -> Result<EncodedItemPayload, AdapterPumpError> {
    EncodedItemPayload::encode(payload).map_err(|_| AdapterPumpError::BatchCapacity)
}

fn clip_safe_text<const MAX: usize>(
    field: &'static str,
    raw: &str,
    max_bytes: usize,
) -> Result<SafeText<MAX>, AdapterPumpError> {
    let cap = max_bytes.min(MAX);
    if raw.len() <= cap {
        return SafeText::new(field, raw).map_err(|_| AdapterPumpError::BatchCapacity);
    }
    let prefix_limit = cap.saturating_sub(TRUNCATED_MARKER.len());
    let mut end = prefix_limit.min(raw.len());
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + TRUNCATED_MARKER.len());
    out.push_str(&raw[..end]);
    if cap >= TRUNCATED_MARKER.len() {
        out.push_str(TRUNCATED_MARKER);
    }
    SafeText::new(field, out).map_err(|_| AdapterPumpError::BatchCapacity)
}

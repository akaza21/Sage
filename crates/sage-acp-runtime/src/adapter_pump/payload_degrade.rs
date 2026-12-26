use sage_acp_core::PayloadMeasurement;
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{NormalizedPayload, ToolExecution},
};
use sage_acp_store::EncodedItemPayload;
use sage_core::text::clip_utf8;

use super::{
    error::AdapterPumpError,
    payload::{payload_encode, payload_estimate_bytes, payload_measure},
};

const TRUNCATED_MARKER: &str = "\n… [truncated to fit 256 KiB item limit]";
const OVERSIZED_TOOL_OUTPUT_NOTICE: &str = "Tool output exceeded 256 KiB item limit; omitted";

pub(super) fn fit_observation_payload(
    payload: NormalizedPayload,
) -> Result<(NormalizedPayload, Option<EncodedItemPayload>, usize), AdapterPumpError> {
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

pub(super) fn encode_observation_or_degrade(
    payload: &mut NormalizedPayload,
) -> Result<EncodedItemPayload, AdapterPumpError> {
    payload_encode(payload).or_else(|_| degrade_in_place(payload))
}

pub(super) fn measure_observation_or_degrade(
    payload: &mut NormalizedPayload,
) -> Result<PayloadMeasurement, AdapterPumpError> {
    payload_measure(payload).or_else(|_| {
        let encoded = degrade_in_place(payload)?;
        Ok(PayloadMeasurement {
            digest: encoded.digest().to_owned(),
            bytes: encoded.len(),
        })
    })
}

fn degrade_in_place(
    payload: &mut NormalizedPayload,
) -> Result<EncodedItemPayload, AdapterPumpError> {
    let owned = std::mem::replace(payload, NormalizedPayload::CompactionNotice);
    let (degraded, encoded) = degrade_observation_payload(owned)?;
    *payload = degraded;
    Ok(encoded)
}

type Fitted = (NormalizedPayload, EncodedItemPayload);

fn first_fitting<T>(
    sizes: impl IntoIterator<Item = T>,
    build: impl Fn(T) -> Result<NormalizedPayload, AdapterPumpError>,
) -> Result<Fitted, AdapterPumpError> {
    for size in sizes {
        if let Ok(fitted) = encoded(build(size)?) {
            return Ok(fitted);
        }
    }
    Err(AdapterPumpError::BatchCapacity)
}

fn encoded(payload: NormalizedPayload) -> Result<Fitted, AdapterPumpError> {
    let encoded = payload_encode(&payload)?;
    Ok((payload, encoded))
}

fn degrade_observation_payload(payload: NormalizedPayload) -> Result<Fitted, AdapterPumpError> {
    match payload {
        NormalizedPayload::ToolCall {
            category,
            label,
            input_summary,
            output_summary,
            locations,
            command_activity,
            execution,
        } => first_fitting([(16_384, true), (4_096, false)], |(cap, whole)| {
            let clipped = |field, text: &Option<SafeText<65536>>| {
                let text = text.as_ref();
                text.map(|text| clip_safe_text(field, text.as_str(), cap))
                    .transpose()
            };
            Ok(NormalizedPayload::ToolCall {
                category,
                label: label.clone(),
                input_summary: clipped("inputSummary", &input_summary)?,
                output_summary: clipped("outputSummary", &output_summary)?,
                locations: if whole {
                    locations.clone()
                } else {
                    BoundedVec::default()
                },
                command_activity,
                execution: ToolExecution {
                    output_tail: None,
                    output_head: None,
                    output_truncated: true,
                    progress: execution.progress.clone().filter(|_| whole),
                    cwd: execution.cwd.clone().filter(|_| whole),
                    ..execution.clone()
                },
            })
        })
        .or_else(|_| {
            encoded(NormalizedPayload::ToolCall {
                category,
                label: clip_safe_text("label", label.as_str(), 128)?,
                input_summary: None,
                output_summary: Some(clip_safe_text(
                    "outputSummary",
                    OVERSIZED_TOOL_OUTPUT_NOTICE,
                    usize::MAX,
                )?),
                locations: BoundedVec::default(),
                command_activity,
                execution: ToolExecution {
                    exit_code: execution.exit_code,
                    output_truncated: true,
                    task_lifecycle: execution.task_lifecycle,
                    ..ToolExecution::default()
                },
            })
        }),
        NormalizedPayload::Text { text, phase } => {
            degrade_single_text(&text, |text| NormalizedPayload::Text { text, phase })
        }
        NormalizedPayload::UserPrompt { text } => {
            degrade_single_text(&text, |text| NormalizedPayload::UserPrompt { text })
        }
        NormalizedPayload::ThoughtSummary {
            summary,
            duration_ms,
            estimated_tokens,
        } => degrade_single_text(&summary, |summary| NormalizedPayload::ThoughtSummary {
            summary,
            duration_ms,
            estimated_tokens,
        }),
        NormalizedPayload::Plan { summary } => {
            degrade_single_text(&summary, |summary| NormalizedPayload::Plan { summary })
        }
        NormalizedPayload::ExtensionMessage { label, text, .. } => {
            first_fitting([8_192, 2_048, 512], |cap| {
                Ok(NormalizedPayload::ExtensionMessage {
                    label: clip_safe_text("label", label.as_str(), 128)?,
                    text: clip_safe_text("text", text.as_str(), cap)?,
                    details: None,
                })
            })
            .or_else(|_| {
                unsupported_fallback(
                    "oversizedExtension",
                    "Extension message exceeded 256 KiB limit",
                )
            })
        }
        NormalizedPayload::PlanEntries { entries } => first_fitting([32, 8, 1], |count| {
            let kept = entries.as_slice().iter().take(count).cloned().collect();
            let entries =
                BoundedVec::new("entries", kept).map_err(|_| AdapterPumpError::BatchCapacity)?;
            Ok(NormalizedPayload::PlanEntries { entries })
        })
        .or_else(|_| unsupported_fallback("oversizedPlan", "Plan entries exceeded 256 KiB limit")),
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
        } => first_fitting([4_096, 512, 128], |cap| {
            Ok(NormalizedPayload::FileChangeDiff {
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
            })
        })
        .or_else(|error| {
            if pair_available || truncated {
                return Err(error);
            }
            unsupported_fallback(
                "oversizedDiff",
                "File change metadata exceeded 256 KiB limit",
            )
        }),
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
        } => first_fitting(
            [(Some(4_096), true), (Some(512), false), (None, false)],
            |(cap, whole)| {
                let message = message.as_ref().zip(cap);
                Ok(NormalizedPayload::Collaboration {
                    label: clip_safe_text("label", label.as_str(), 256)?,
                    message: message
                        .map(|(text, cap)| clip_safe_text("message", text.as_str(), cap))
                        .transpose()?,
                    receiver_labels: if whole {
                        receiver_labels.clone()
                    } else {
                        BoundedVec::default()
                    },
                    operation: operation.clone(),
                    agent_key: agent_key.clone(),
                    agent_keys: if whole {
                        agent_keys.clone()
                    } else {
                        BoundedVec::default()
                    },
                    agent_states: BoundedVec::default(),
                    model: model.clone(),
                    reasoning_effort: reasoning_effort.clone(),
                })
            },
        ),
        NormalizedPayload::Error {
            kind,
            code,
            message,
            retryable,
            reason,
        } => first_fitting([4_096, 1_024, 256], |cap| {
            Ok(NormalizedPayload::Error {
                kind,
                code: clip_safe_text("code", code.as_str(), 128)?,
                message: clip_safe_text("message", message.as_str(), cap)?,
                retryable,
                reason: reason.clone(),
            })
        })
        .or_else(|_| {
            unsupported_fallback("oversizedError", "Error payload exceeded 256 KiB limit")
        }),
        NormalizedPayload::Image { .. } => unsupported_fallback(
            "oversizedImage",
            "Image exceeded 256 KiB item limit; omitted",
        ),
        NormalizedPayload::Unsupported {
            external_kind,
            summary,
        } => encoded(NormalizedPayload::Unsupported {
            external_kind: clip_safe_text("externalKind", external_kind.as_str(), 128)?,
            summary: clip_safe_text("summary", summary.as_str(), 2_048)?,
        }),
        NormalizedPayload::Usage { .. }
        | NormalizedPayload::CompactionNotice
        | NormalizedPayload::PermissionRequest { .. } => Err(AdapterPumpError::BatchCapacity),
    }
}

fn degrade_single_text(
    raw: &SafeText<262144>,
    build: impl Fn(SafeText<262144>) -> NormalizedPayload,
) -> Result<Fitted, AdapterPumpError> {
    first_fitting([128_000, 32_000, 8_192, 1_024], |cap| {
        clip_safe_text("text", raw.as_str(), cap).map(&build)
    })
    .or_else(|_| unsupported_fallback("oversizedText", "Text item exceeded 256 KiB item limit"))
}

fn unsupported_fallback(kind: &str, summary: &str) -> Result<Fitted, AdapterPumpError> {
    encoded(NormalizedPayload::Unsupported {
        external_kind: clip_safe_text("externalKind", kind, usize::MAX)?,
        summary: clip_safe_text("summary", summary, usize::MAX)?,
    })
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
    let end = clip_utf8(raw, prefix_limit).len();
    let mut out = String::with_capacity(end + TRUNCATED_MARKER.len());
    out.push_str(&raw[..end]);
    if cap >= TRUNCATED_MARKER.len() {
        out.push_str(TRUNCATED_MARKER);
    }
    SafeText::new(field, out).map_err(|_| AdapterPumpError::BatchCapacity)
}

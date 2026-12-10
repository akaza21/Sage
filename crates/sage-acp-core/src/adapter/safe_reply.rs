use sage_core::limits::ERROR_REPLY_MAX_BYTES;
use serde_json::json;

use crate::transport::{
    EnvelopeId, EnvelopeReason, EnvelopeSpec, OutboundFrame, ScannedEnvelope, scan_envelope,
};

use super::{AdapterBatch, AdapterEgress, AdapterRuntimeError, EgressToken, HarnessReplyKind};

/// Builds a bounded JSON-RPC error reply (`<= ERROR_REPLY_MAX_BYTES`) for an
/// oversized or structurally dense server request so the harness never hangs
/// waiting for a response.
pub(super) fn default_oversized_request_reply(
    spec: EnvelopeSpec,
    envelope: &ScannedEnvelope,
) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
    if spec != EnvelopeSpec::JSON_RPC {
        return Ok(None);
    }
    let Some(id_value) = envelope.id.as_ref().and_then(EnvelopeId::to_json_value) else {
        return Ok(None);
    };
    let message = match envelope.reason {
        EnvelopeReason::Oversize => "Request exceeded frame size limit",
        EnvelopeReason::Dense(_) => "Request exceeded structural complexity limit",
    };
    let Some(egress) = build_json_rpc_error_reply(id_value, -32000, message) else {
        return Ok(None);
    };
    Ok(Some(AdapterBatch::new(Vec::new(), vec![egress])?))
}

/// Builds a bounded JSON-RPC `-32000` downgrade reply (`<= ERROR_REPLY_MAX_BYTES`)
/// when a large harness reply cannot fit in the normal reply lane.
pub(super) fn default_downgrade_reply(
    spec: EnvelopeSpec,
    frame: &OutboundFrame,
) -> Option<AdapterEgress> {
    if spec != EnvelopeSpec::JSON_RPC {
        return None;
    }
    let scanned = scan_envelope(
        frame.payload(),
        EnvelopeSpec::JSON_RPC,
        EnvelopeReason::Oversize,
    );
    let id_value = scanned.id.as_ref().and_then(EnvelopeId::to_json_value)?;
    build_json_rpc_error_reply(id_value, -32000, "Response too large; use line/limit")
}

fn build_json_rpc_error_reply(
    id: serde_json::Value,
    code: i32,
    message: &str,
) -> Option<AdapterEgress> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    });
    let bytes = serde_json::to_vec(&payload).ok()?;
    if bytes.len().saturating_add(1) > ERROR_REPLY_MAX_BYTES {
        return None;
    }
    let frame = OutboundFrame::new(bytes).ok()?;
    Some(AdapterEgress::new(
        frame,
        EgressToken::harness_reply(HarnessReplyKind::Rejected),
    ))
}

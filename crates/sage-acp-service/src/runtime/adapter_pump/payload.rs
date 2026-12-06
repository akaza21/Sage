use sage_acp_core::payload::PayloadWriter;
pub(super) use sage_acp_core::payload::{PayloadMeasurement, hex};
use sage_acp_protocol::intent::NormalizedPayload;
use sage_core::limits::LIMITS;

use super::error::AdapterPumpError;

fn finish(writer: PayloadWriter) -> Result<(Option<String>, PayloadMeasurement), AdapterPumpError> {
    writer.finish().ok_or(AdapterPumpError::BatchCapacity)
}

pub(super) fn payload_measure(
    payload: &NormalizedPayload,
) -> Result<PayloadMeasurement, AdapterPumpError> {
    let mut writer = PayloadWriter::new(LIMITS.wire.normalized_item_bytes as usize, true);
    serde_json::to_writer(&mut writer, payload).map_err(|_| AdapterPumpError::BatchCapacity)?;
    let (json, measurement) = finish(writer)?;
    if let Some(json) = json {
        sage_acp_store::store::facts::cache_encoded_payload(
            measurement.digest.clone(),
            payload.clone(),
            json,
        );
    }
    Ok(measurement)
}

#[cfg(all(test, feature = "fixture"))]
pub(crate) fn normalized_payload_bytes(
    payload: &NormalizedPayload,
) -> Result<usize, AdapterPumpError> {
    payload_measure(payload).map(|measurement| measurement.bytes)
}

pub(super) fn payload_json(
    payload: &NormalizedPayload,
) -> Result<(String, PayloadMeasurement), AdapterPumpError> {
    let mut writer = PayloadWriter::new(LIMITS.wire.permission_payload_bytes as usize, true);
    serde_json::to_writer(&mut writer, payload).map_err(|_| AdapterPumpError::BatchCapacity)?;
    let (json, measurement) = finish(writer)?;
    Ok((json.ok_or(AdapterPumpError::BatchCapacity)?, measurement))
}

use sage_acp_core::AdapterRuntimeError;
use sage_acp_core::ReplyStream;
use sage_core::limits::LIMITS;

pub(super) fn append_snapshot(
    snapshot: &mut Option<ReplyStream>,
    delta: &str,
) -> Result<String, AdapterRuntimeError> {
    let mut stream = snapshot.take().ok_or(AdapterRuntimeError::Operation)?;
    let max_bytes =
        (LIMITS.wire.normalized_item_bytes as usize).min(LIMITS.wire.item_bytes_per_turn as usize);
    let room = max_bytes.saturating_sub(stream.len());
    if room > 0 {
        let mut end = delta.len().min(room);
        while end > 0 && !delta.is_char_boundary(end) {
            end -= 1;
        }
        if end > 0 {
            let _ = stream.push(&delta[..end]);
        }
    }
    let shown = bounded(stream.streaming())?;
    *snapshot = Some(stream);
    Ok(shown)
}

pub(super) fn closed_snapshot(
    snapshot: &mut Option<ReplyStream>,
) -> Result<String, AdapterRuntimeError> {
    let mut stream = snapshot.take().ok_or(AdapterRuntimeError::Operation)?;
    bounded(stream.finished())
}

fn bounded(shown: String) -> Result<String, AdapterRuntimeError> {
    if within_item_limits(shown.len()) {
        Ok(shown)
    } else {
        Err(AdapterRuntimeError::BatchBytes)
    }
}

fn within_item_limits(size: usize) -> bool {
    size <= LIMITS.wire.normalized_item_bytes as usize
        && size <= LIMITS.wire.item_bytes_per_turn as usize
}

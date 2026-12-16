use serde_json::Value;

pub(super) fn safe_frame_diagnostic(chunk: &[u8]) -> (Option<String>, String, String) {
    const DIAGNOSTIC_BYTES: usize = 1024;

    let truncated = chunk.len() > DIAGNOSTIC_BYTES;
    let preview = &chunk[..chunk.len().min(DIAGNOSTIC_BYTES)];
    let parsed = serde_json::from_slice::<Value>(preview).ok();
    let method = parsed
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|object| object.get("method"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let json = parsed
        .map(|v| redact_frame_value(v, false))
        .and_then(|value| serde_json::to_string(&value).ok())
        .unwrap_or_else(|| format!("<non-json-or-fragment bytes={}>", chunk.len()));
    let json = if truncated {
        format!("{json}<truncated>")
    } else {
        json
    };
    let hex = json
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    (method, json, hex)
}

fn redact_frame_value(value: Value, in_error: bool) -> Value {
    match value {
        Value::String(value) => Value::String(format!("<redacted:{}>", value.len())),
        Value::Array(values) => Value::Array(
            values
                .into_iter()
                .map(|v| redact_frame_value(v, in_error))
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| {
                    let next = match (key.as_str(), value) {
                        ("method" | "status", v) => v,
                        ("error", v @ Value::Object(_)) => redact_frame_value(v, true),
                        ("message" | "type", Value::String(msg)) if in_error => {
                            let safe =
                                sage_acp_core::redact_prose_hiding_paths("errorMessage", &msg, 256)
                                    .unwrap_or_else(|_| format!("<redacted:{}>", msg.len()));
                            Value::String(safe)
                        }
                        (_, v) => redact_frame_value(v, in_error),
                    };
                    (key, next)
                })
                .collect(),
        ),
        value => value,
    }
}

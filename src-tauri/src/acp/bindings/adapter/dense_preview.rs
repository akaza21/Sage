use serde_json::Value;

pub(crate) const TRUNCATED_PAYLOAD_SUFFIX: &str = "\n...[truncated oversized payload]";

/// Serializes up to `max_bytes` of any JSON value without visiting remaining
/// nodes once full, keeping runtime strictly `O(max_bytes)`.
pub(crate) fn write_bounded_json_preview(value: &Value, out: &mut String, max_bytes: usize) {
    if out.len() >= max_bytes {
        return;
    }
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => {
            let remaining = max_bytes.saturating_sub(out.len());
            let mut end = text.len().min(remaining);
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            out.push_str(&text[..end]);
            if end < text.len() {
                out.push_str(TRUNCATED_PAYLOAD_SUFFIX);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if out.len() >= max_bytes {
                    out.push_str("...");
                    break;
                }
                if index > 0 {
                    out.push_str(", ");
                }
                write_bounded_json_preview(item, out, max_bytes);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            for (index, (key, entry_value)) in entries.iter().enumerate() {
                if out.len() >= max_bytes {
                    out.push_str("...");
                    break;
                }
                if index > 0 {
                    out.push_str(", ");
                }
                let remaining = max_bytes.saturating_sub(out.len());
                let mut end = key.len().min(remaining).min(128);
                while end > 0 && !key.is_char_boundary(end) {
                    end -= 1;
                }
                out.push_str(&key[..end]);
                out.push_str(": ");
                write_bounded_json_preview(entry_value, out, max_bytes);
            }
            out.push('}');
        }
    }
}

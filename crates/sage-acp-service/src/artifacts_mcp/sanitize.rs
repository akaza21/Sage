use sage_core::artifacts::{ArtifactKind, MAX_CONTENT_BYTES};
use sage_core::widget_spec::{WidgetSpecError, parse_and_validate_widget};

use super::mcp::ArtifactsPortError;

/// Strict MCP boundary validation for artifact content (`AGENTS.md`):
/// - Enforces bounded payload size and rejects NUL bytes.
/// - Rejects local `file:` URIs and Windows UNC paths (`\\server\share`, `\\?\`, `\\.\`)
///   inside SVG, HTML, and media payloads so untrusted markup cannot read local files.
/// - Rejects active script vectors (`<script`, `javascript:`, `<foreignObject`, `on*=`) in SVG.
pub fn validate_artifact_payload(
    kind: ArtifactKind,
    content: &str,
) -> Result<(), ArtifactsPortError> {
    if content.contains('\0') {
        return Err(ArtifactsPortError::InvalidParams(
            "artifact content must not contain NUL bytes".into(),
        ));
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ArtifactsPortError::Capacity(format!(
            "artifact content exceeds {MAX_CONTENT_BYTES} bytes (512 KiB)"
        )));
    }

    match kind {
        ArtifactKind::Svg => {
            reject_local_file_and_unc_refs("SVG", content)?;
            reject_unsafe_svg_vectors(content)?;
        }
        ArtifactKind::Html => {
            reject_local_file_and_unc_refs("HTML", content)?;
        }
        ArtifactKind::Image | ArtifactKind::Audio | ArtifactKind::Video => {
            reject_local_file_and_unc_refs(kind.as_str(), content)?;
        }
        ArtifactKind::Widget => {
            parse_and_validate_widget(content).map_err(|err| match err {
                WidgetSpecError::PayloadTooLarge { .. } => {
                    ArtifactsPortError::Capacity(err.to_string())
                }
                other => ArtifactsPortError::InvalidParams(other.to_string()),
            })?;
        }
        ArtifactKind::Markdown | ArtifactKind::Mermaid | ArtifactKind::Csv | ArtifactKind::Code => {
        }
    }
    Ok(())
}

fn reject_local_file_and_unc_refs(label: &str, content: &str) -> Result<(), ArtifactsPortError> {
    let normalized = normalize_for_uri_scan(content);
    if contains_file_scheme(&normalized) {
        return Err(ArtifactsPortError::InvalidParams(format!(
            "{label} artifact payload rejected: local file:// URI is not permitted"
        )));
    }
    if contains_unc_path(content) || contains_unc_path(&normalized) {
        return Err(ArtifactsPortError::InvalidParams(format!(
            "{label} artifact payload rejected: UNC path is not permitted"
        )));
    }
    if contains_local_drive_attr_ref(&normalized) {
        return Err(ArtifactsPortError::InvalidParams(format!(
            "{label} artifact payload rejected: local drive path reference is not permitted"
        )));
    }
    Ok(())
}

fn reject_unsafe_svg_vectors(content: &str) -> Result<(), ArtifactsPortError> {
    let lower = content.to_ascii_lowercase();
    let compact = normalize_for_uri_scan(content);
    if lower.contains("<script") || compact.contains("<script") {
        return Err(ArtifactsPortError::InvalidParams(
            "SVG artifact payload rejected: <script> elements are not permitted".into(),
        ));
    }
    if lower.contains("<foreignobject") || compact.contains("<foreignobject") {
        return Err(ArtifactsPortError::InvalidParams(
            "SVG artifact payload rejected: <foreignObject> elements are not permitted".into(),
        ));
    }
    if compact.contains("javascript:") {
        return Err(ArtifactsPortError::InvalidParams(
            "SVG artifact payload rejected: javascript: URIs are not permitted".into(),
        ));
    }
    if has_inline_event_handler(&lower) {
        return Err(ArtifactsPortError::InvalidParams(
            "SVG artifact payload rejected: inline event handlers are not permitted".into(),
        ));
    }
    Ok(())
}

fn normalize_for_uri_scan(raw: &str) -> String {
    let decoded = decode_basic_entities(raw);
    let mut out = String::with_capacity(decoded.len());
    for ch in decoded.chars() {
        if ch.is_ascii_control() {
            continue;
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

fn decode_basic_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && i + 3 < bytes.len()
            && bytes[i + 1] == b'#'
            && let Some(semi_rel) = bytes[i + 2..].iter().take(10).position(|&b| b == b';')
        {
            let body = &raw[i + 2..i + 2 + semi_rel];
            let code = if let Some(hex) = body.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()
            } else {
                body.parse::<u32>().ok()
            };
            if let Some(ch) = code.and_then(char::from_u32) {
                out.push(ch);
                i += 3 + semi_rel;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn contains_file_scheme(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        if &bytes[i..i + 5] == b"file:" {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'_' | b'-' | b'.'));
            if prev_ok {
                let after = lower[i + 5..].trim_start();
                if after.starts_with('/') || after.starts_with('\\') {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn contains_unc_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes[i] == b'\\' && bytes[i + 1] == b'\\' {
            let next = bytes[i + 2];
            if next.is_ascii_alphanumeric() || matches!(next, b'?' | b'.' | b'_') {
                return true;
            }
        }
    }
    false
}

fn contains_local_drive_attr_ref(lower: &str) -> bool {
    const ATTR_PREFIXES: &[&str] = &[
        "href=\"",
        "href='",
        "src=\"",
        "src='",
        "xlink:href=\"",
        "xlink:href='",
        "url(",
    ];
    for prefix in ATTR_PREFIXES {
        let mut rest = lower;
        while let Some(pos) = rest.find(prefix) {
            let after = rest[pos + prefix.len()..]
                .trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\''));
            let b = after.as_bytes();
            if b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'\\' | b'/')
            {
                return true;
            }
            rest = &rest[pos + prefix.len()..];
        }
    }
    false
}

fn has_inline_event_handler(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        let boundary = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'/';
        if boundary
            && bytes[i] == b'o'
            && bytes[i + 1] == b'n'
            && bytes[i + 2].is_ascii_alphabetic()
        {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                return true;
            }
        }
        i += 1;
    }
    false
}

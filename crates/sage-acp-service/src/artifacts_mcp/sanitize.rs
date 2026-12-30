use sage_core::artifacts::{ArtifactKind, MAX_CONTENT_BYTES};
use sage_core::widget_spec::{WidgetSpecError, parse_and_validate_widget};

use sage_acp_core::ArtifactToolError;

/// Strict MCP boundary validation for artifact content (`AGENTS.md`):
/// - Enforces bounded payload size and rejects NUL bytes.
/// - Rejects local `file:` URIs and Windows UNC paths (`\\server\share`, `\\?\`, `\\.\`)
///   inside SVG, HTML, and media payloads so untrusted markup cannot read local files.
/// - Rejects active script vectors (`<script`, `javascript:`, `<foreignObject`, `on*=`) in SVG.
pub fn validate_artifact_payload(
    kind: ArtifactKind,
    content: &str,
) -> Result<(), ArtifactToolError> {
    if content.contains('\0') {
        return Err(ArtifactToolError::InvalidParams(
            "artifact content must not contain NUL bytes".into(),
        ));
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ArtifactToolError::Capacity(format!(
            "artifact content exceeds {MAX_CONTENT_BYTES} bytes (512 KiB)"
        )));
    }
    match kind {
        ArtifactKind::Svg => {
            reject_local_file_and_unc_refs("SVG", content)?;
            reject_unsafe_svg_vectors(content)?;
        }
        ArtifactKind::Html => reject_local_file_and_unc_refs("HTML", content)?,
        ArtifactKind::Image | ArtifactKind::Audio | ArtifactKind::Video => {
            reject_local_file_and_unc_refs(kind.as_str(), content)?;
            if content.trim_start().starts_with('{') && content.contains("\"sageMedia\"") {
                let manifest: sage_core::artifacts::ArtifactMediaManifest =
                    serde_json::from_str(content.trim()).map_err(|err| {
                        ArtifactToolError::InvalidParams(format!(
                            "invalid sageMedia manifest JSON: {err}"
                        ))
                    })?;
                manifest
                    .validate()
                    .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            }
        }
        ArtifactKind::Widget => {
            parse_and_validate_widget(content).map_err(|err| match err {
                WidgetSpecError::PayloadTooLarge { .. } => {
                    ArtifactToolError::Capacity(err.to_string())
                }
                other => ArtifactToolError::InvalidParams(other.to_string()),
            })?;
        }
        ArtifactKind::Markdown | ArtifactKind::Mermaid | ArtifactKind::Csv | ArtifactKind::Code => {
        }
    }
    Ok(())
}

fn reject_local_file_and_unc_refs(label: &str, content: &str) -> Result<(), ArtifactToolError> {
    let normalized = normalize_for_uri_scan(content);
    for (bad, reason) in [
        (contains_file_scheme(&normalized), "local file:// URI"),
        (
            contains_unc_path(content) || contains_unc_path(&normalized),
            "UNC path",
        ),
        (
            contains_local_drive_attr_ref(&normalized),
            "local drive path reference",
        ),
    ] {
        if bad {
            return Err(ArtifactToolError::InvalidParams(format!(
                "{label} artifact payload rejected: {reason} is not permitted"
            )));
        }
    }
    Ok(())
}

fn reject_unsafe_svg_vectors(content: &str) -> Result<(), ArtifactToolError> {
    let (lower, compact) = (
        content.to_ascii_lowercase(),
        normalize_for_uri_scan(content),
    );
    for (bad, reason) in [
        (
            lower.contains("<script") || compact.contains("<script"),
            "<script> elements",
        ),
        (
            lower.contains("<foreignobject") || compact.contains("<foreignobject"),
            "<foreignObject> elements",
        ),
        (compact.contains("javascript:"), "javascript: URIs"),
        (has_inline_event_handler(&lower), "inline event handlers"),
    ] {
        if bad {
            return Err(ArtifactToolError::InvalidParams(format!(
                "SVG artifact payload rejected: {reason} are not permitted"
            )));
        }
    }
    Ok(())
}

fn normalize_for_uri_scan(raw: &str) -> String {
    decode_basic_entities(raw)
        .chars()
        .filter(|ch| !ch.is_ascii_control())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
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
    text.as_bytes().windows(3).any(|w| {
        w[0] == b'\\'
            && w[1] == b'\\'
            && (w[2].is_ascii_alphanumeric() || matches!(w[2], b'?' | b'.' | b'_'))
    })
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
    ATTR_PREFIXES.iter().any(|prefix| {
        let mut rest = lower;
        while let Some(pos) = rest.find(prefix) {
            rest = &rest[pos + prefix.len()..];
            let b = rest
                .trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\''))
                .as_bytes();
            if b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'\\' | b'/')
            {
                return true;
            }
        }
        false
    })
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

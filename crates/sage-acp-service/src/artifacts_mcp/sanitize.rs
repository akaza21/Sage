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
            reject_unsafe_svg_vectors(content)
        }
        ArtifactKind::Html => reject_local_file_and_unc_refs("HTML", content),
        ArtifactKind::Image | ArtifactKind::Audio | ArtifactKind::Video => {
            reject_local_file_and_unc_refs(kind.as_str(), content)
        }
        ArtifactKind::Widget => match parse_and_validate_widget(content) {
            Ok(_) => Ok(()),
            Err(error @ WidgetSpecError::PayloadTooLarge { .. }) => {
                Err(ArtifactToolError::Capacity(error.to_string()))
            }
            Err(error) => Err(ArtifactToolError::InvalidParams(error.to_string())),
        },
        ArtifactKind::Markdown | ArtifactKind::Mermaid | ArtifactKind::Csv | ArtifactKind::Code => {
            Ok(())
        }
    }
}

fn refuse_if(label: &str, checks: &[(bool, &str)]) -> Result<(), ArtifactToolError> {
    let Some((_, what)) = checks.iter().find(|(found, _)| *found) else {
        return Ok(());
    };
    Err(ArtifactToolError::InvalidParams(format!(
        "{label} artifact payload rejected: {what} not permitted"
    )))
}

fn reject_local_file_and_unc_refs(label: &str, content: &str) -> Result<(), ArtifactToolError> {
    let normalized = normalize_for_uri_scan(content);
    let unc = contains_unc_path(content) || contains_unc_path(&normalized);
    refuse_if(
        label,
        &[
            (contains_file_scheme(&normalized), "local file:// URI is"),
            (unc, "UNC path is"),
            (
                contains_local_drive_attr_ref(&normalized),
                "local drive path reference is",
            ),
        ],
    )
}

fn reject_unsafe_svg_vectors(content: &str) -> Result<(), ArtifactToolError> {
    let lower = content.to_ascii_lowercase();
    let compact = normalize_for_uri_scan(content);
    let element = |tag| lower.contains(tag) || compact.contains(tag);
    refuse_if(
        "SVG",
        &[
            (element("<script"), "<script> elements are"),
            (element("<foreignobject"), "<foreignObject> elements are"),
            (compact.contains("javascript:"), "javascript: URIs are"),
            (
                has_inline_event_handler(&lower),
                "inline event handlers are",
            ),
        ],
    )
}

fn normalize_for_uri_scan(raw: &str) -> String {
    let decoded = decode_basic_entities(raw);
    let shown = decoded.chars().filter(|ch| !ch.is_ascii_control());
    shown.map(|ch| ch.to_ascii_lowercase()).collect()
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
    lower.match_indices("file:").any(|(at, scheme)| {
        let part_of_word = lower[..at].ends_with(|before: char| {
            before.is_ascii_alphanumeric() || matches!(before, '_' | '-' | '.')
        });
        let after = lower[at + scheme.len()..].trim_start();
        !part_of_word && after.starts_with(['/', '\\'])
    })
}

fn contains_unc_path(text: &str) -> bool {
    text.as_bytes().windows(3).any(|bytes| {
        bytes.starts_with(br"\\")
            && (bytes[2].is_ascii_alphanumeric() || matches!(bytes[2], b'?' | b'.' | b'_'))
    })
}

fn contains_local_drive_attr_ref(lower: &str) -> bool {
    let is_drive = |value: &str| {
        let value =
            value.trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\''));
        matches!(value.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
    };
    ["href=\"", "href='", "src=\"", "src='", "url("]
        .iter()
        .any(|prefix| {
            lower
                .match_indices(prefix)
                .any(|(at, prefix)| is_drive(&lower[at + prefix.len()..]))
        })
}

fn has_inline_event_handler(lower: &str) -> bool {
    lower.match_indices("on").any(|(at, _)| {
        let starts_attribute = at == 0
            || lower[..at].ends_with(|before: char| before.is_ascii_whitespace() || before == '/');
        let name = &lower[at + 2..];
        let after = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        starts_attribute
            && at + 4 < lower.len()
            && after.len() < name.len()
            && after
                .trim_start_matches(|c: char| c.is_ascii_whitespace())
                .starts_with('=')
    })
}

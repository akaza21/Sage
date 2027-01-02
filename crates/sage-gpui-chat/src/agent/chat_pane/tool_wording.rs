//! Words for a tool call that follow its state, so a row never reports work that has not happened.

use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;
use sage_core::text::clip_chars;

/// The done, running and plain form of what a file tool does, and the files it does it to.
fn file_action(
    presentation: &ToolPresentation,
) -> Option<([&'static str; 3], &[SafeResourceLocation])> {
    let (verbs, resources) = match presentation {
        ToolPresentation::Edit { resources, .. } => (["Edited", "Editing", "edit"], resources),
        ToolPresentation::Create { resources, .. } => {
            (["Created", "Creating", "create"], resources)
        }
        ToolPresentation::Delete { resources, .. } => {
            (["Deleted", "Deleting", "delete"], resources)
        }
        ToolPresentation::Move { resources, .. } => (["Moved", "Moving", "move"], resources),
        ToolPresentation::Read { resources, .. } => (["Read", "Reading", "read"], resources),
        ToolPresentation::List { resources, .. } => (["Listed", "Listing", "list"], resources),
        ToolPresentation::ImageView { resources, .. } => (["Viewed", "Viewing", "view"], resources),
        _ => return None,
    };
    Some((verbs, resources.as_slice()))
}

fn label_of(presentation: &ToolPresentation) -> &str {
    let (ToolPresentation::Read { label, .. }
    | ToolPresentation::Edit { label, .. }
    | ToolPresentation::Create { label, .. }
    | ToolPresentation::Delete { label, .. }
    | ToolPresentation::Move { label, .. }
    | ToolPresentation::List { label, .. }
    | ToolPresentation::Search { label, .. }
    | ToolPresentation::Execute { label, .. }
    | ToolPresentation::Fetch { label, .. }
    | ToolPresentation::WebSearch { label, .. }
    | ToolPresentation::ImageView { label, .. }
    | ToolPresentation::Think { label }
    | ToolPresentation::SwitchMode { label, .. }
    | ToolPresentation::Mcp { label, .. }
    | ToolPresentation::Subagent { label, .. }
    | ToolPresentation::Other { label, .. }) = presentation;
    label.as_str().trim()
}

/// The line of a file tool, or `None` for any other tool.
pub(super) fn file_tool_line(
    presentation: &ToolPresentation,
    state: Option<ToolState>,
    input: Option<&str>,
) -> Option<String> {
    let ([done, running, plain], files) = file_action(presentation)?;
    let verb = match state {
        Some(ToolState::WaitingForApproval) => format!("Wants to {plain}"),
        Some(ToolState::Failed | ToolState::Declined | ToolState::Cancelled) => {
            format!("{}{}", plain[..1].to_uppercase(), &plain[1..])
        }
        Some(ToolState::InProgress | ToolState::Pending) => running.to_owned(),
        _ => done.to_owned(),
    };
    if let Some(path) = files.iter().find_map(path_of) {
        return Some(format!("{verb} {path}"));
    }
    let label = match label_of(presentation) {
        "" if matches!(presentation, ToolPresentation::ImageView { .. }) => "image",
        label => label,
    };
    Some(if is_generic_file_label(label) {
        match input.and_then(extract_path_from_input) {
            Some(path) => format!("{verb} {path}"),
            None if label.is_empty() => verb,
            None => label.to_owned(),
        }
    } else {
        match label.split_once(' ') {
            Some((first, rest)) if is_file_verb(first) => format!("{verb} {rest}"),
            _ => format!("{verb} {label}"),
        }
    })
}

fn path_of(location: &SafeResourceLocation) -> Option<String> {
    if let Some(file) = location.named() {
        let path = file.relative_path.as_str().trim();
        return (!path.is_empty()).then(|| path.to_owned());
    }
    let SafeResourceLocation::Unavailable { label, .. } = location else {
        return None;
    };
    let label = label.as_str().trim();
    label
        .contains(['/', '\\'])
        .then(|| concise_path_display(label))
}

/// The word at the end of a row for a tool call that did not simply run.
pub(super) fn tool_state_word(state: Option<ToolState>) -> Option<&'static str> {
    match state? {
        ToolState::Failed => Some("failed"),
        ToolState::WaitingForApproval => Some("approval"),
        ToolState::Declined => Some("declined"),
        ToolState::Cancelled => Some("stopped"),
        ToolState::Pending | ToolState::InProgress | ToolState::Completed => None,
    }
}

/// The line of any tool call for places that show one line and no separate state.
pub(super) fn tool_preview_line(
    presentation: &ToolPresentation,
    state: Option<ToolState>,
    input: Option<&str>,
) -> String {
    if let Some(line) = file_tool_line(presentation, state, input) {
        return match tool_state_word(state) {
            Some(word) if state != Some(ToolState::WaitingForApproval) => {
                format!("{line} · {word}")
            }
            _ => line,
        };
    }
    let label = match presentation {
        ToolPresentation::Execute {
            display_command: Some(command),
            ..
        } => command.as_str(),
        _ => label_of(presentation),
    };
    let mut lines = label.lines().map(str::trim);
    let line = lines.find(|line| !line.is_empty()).unwrap_or_default();
    match state {
        Some(ToolState::WaitingForApproval) => format!("{line} · waiting for approval"),
        _ => match tool_state_word(state) {
            Some(word) => format!("{line} · {word}"),
            None => line.to_owned(),
        },
    }
}

fn is_generic_file_label(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "" | "read"
            | "read file"
            | "read_file"
            | "reading"
            | "reading file"
            | "view file"
            | "view_file"
            | "edit"
            | "edit file"
            | "edit_file"
            | "write"
            | "write file"
            | "write_file"
            | "delete"
            | "delete file"
            | "move"
            | "move file"
    )
}

fn is_file_verb(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "read"
            | "reading"
            | "edit"
            | "edited"
            | "editing"
            | "write"
            | "wrote"
            | "writing"
            | "create"
            | "created"
            | "creating"
            | "delete"
            | "deleted"
            | "deleting"
            | "move"
            | "moved"
            | "moving"
            | "view"
            | "viewed"
            | "viewing"
            | "list"
    )
}

fn concise_path_display(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    let cleaned = trimmed
        .strip_prefix("file:///")
        .or_else(|| trimmed.strip_prefix("file://"))
        .unwrap_or(trimmed);
    let normalized = cleaned.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    let short = if parts.len() > 3 && (normalized.starts_with('/') || normalized.contains(':')) {
        format!("…/{}", parts[parts.len() - 3..].join("/"))
    } else {
        normalized
    };
    clip_chars(&short, 100, "…")
}

fn extract_path_from_input(input: &str) -> Option<String> {
    const PATH_KEYS: &[&str] = &[
        "path",
        "file_path",
        "filepath",
        "absolute_path",
        "absolutepath",
        "target_file",
        "targetfile",
        "file",
        "uri",
        "directory",
        "directorypath",
    ];
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{')
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
    {
        for (k, v) in &map {
            let kl = k.to_ascii_lowercase();
            if PATH_KEYS.contains(&kl.as_str())
                && let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty())
            {
                return Some(concise_path_display(s));
            }
        }
    }
    for segment in trimmed.split([',', '\n']) {
        let seg = segment.trim();
        for sep in ['=', ':'] {
            if let Some((k, v)) = seg.split_once(sep) {
                let kl = k.trim().trim_matches('"').to_ascii_lowercase();
                if PATH_KEYS.contains(&kl.as_str()) {
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    if !val.is_empty() {
                        return Some(concise_path_display(val));
                    }
                }
            }
        }
    }
    let first = trimmed.lines().next()?.trim();
    if !first.is_empty() && !first.starts_with('{') && !first.starts_with('[') {
        return Some(concise_path_display(first));
    }
    None
}

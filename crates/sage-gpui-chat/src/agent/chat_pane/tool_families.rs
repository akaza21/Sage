//! Which tool calls belong together, and the line that stands for a group of them.

use std::collections::HashSet;

use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_core::text::{after_prefix, counted};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolFamily {
    Edited,
    Explored,
    Web,
    Shell,
    Subagents,
    Artifact,
    Mcp,
    Other,
}

pub(super) fn family_icon(family: ToolFamily) -> Option<AssetIcon> {
    match family {
        ToolFamily::Shell => Some(AssetIcon::Terminal),
        ToolFamily::Explored => Some(AssetIcon::Eye),
        ToolFamily::Edited => Some(AssetIcon::FileDiff),
        ToolFamily::Web => Some(AssetIcon::Globe),
        ToolFamily::Mcp => Some(AssetIcon::Plug),
        ToolFamily::Other => Some(AssetIcon::Wrench),
        ToolFamily::Subagents | ToolFamily::Artifact => None,
    }
}

/// Returns `true` when a tool label denotes an MCP tool call (including legacy `Execute`
/// projections whose title starts with `MCP Tool `, `mcp:`, or `mcp/`).
pub(super) fn is_mcp_tool_label(label: &str) -> bool {
    let trimmed = label.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("mcp tool ")
        || lower.starts_with("mcp:")
        || lower.starts_with("mcp/")
        || lower == "mcp tool"
}

/// Strips a redundant leading `"MCP Tool "` prefix (case-insensitive) from an MCP tool label.
pub(super) fn strip_mcp_prefix(label: &str) -> &str {
    let trimmed = label.trim();
    after_prefix(trimmed, "mcp tool ")
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
        .unwrap_or(trimmed)
}

/// Strips redundant leading shell prompt markers (`$ `, `> `, `PS> `) so command rows showing a
/// terminal glyph never render two prompt marks (`S-118`).
pub(super) fn strip_leading_shell_prompt(raw: &str) -> &str {
    let mut command = raw.trim();
    while let Some(rest) = ["$ ", "> ", "ps> "]
        .into_iter()
        .find_map(|prompt| after_prefix(command, prompt))
    {
        command = rest.trim_start();
    }
    command
}

/// Detects a Sage artifact mutation tool (`sage_create_artifact`, `sage_update_artifact`, or
/// `sage_patch_artifact`) across Claude, Codex, Antigravity/ACP, and Pi without harness branching.
pub(super) fn canonical_artifact_mutation_tool(p: &ToolPresentation) -> Option<&'static str> {
    let check = |raw: &str| {
        let stripped = strip_mcp_prefix(raw);
        sage_acp_core::canonical_artifact_tool_name(stripped)
            .or_else(|| sage_acp_core::canonical_artifact_tool_name(raw))
    };
    match p {
        ToolPresentation::Mcp {
            tool_label,
            display_title,
            label,
            ..
        } => check(tool_label.as_str())
            .or_else(|| display_title.as_ref().and_then(|t| check(t.as_str())))
            .or_else(|| check(label.as_str())),
        ToolPresentation::Other { label, .. } => check(label.as_str()),
        _ => None,
    }
}

pub(super) fn tool_family(p: &ToolPresentation) -> ToolFamily {
    if canonical_artifact_mutation_tool(p).is_some() {
        return ToolFamily::Artifact;
    }
    match p {
        ToolPresentation::Edit { .. }
        | ToolPresentation::Create { .. }
        | ToolPresentation::Delete { .. }
        | ToolPresentation::Move { .. } => ToolFamily::Edited,
        ToolPresentation::Read { .. }
        | ToolPresentation::List { .. }
        | ToolPresentation::Search { .. }
        | ToolPresentation::ImageView { .. } => ToolFamily::Explored,
        ToolPresentation::WebSearch { .. } | ToolPresentation::Fetch { .. } => ToolFamily::Web,
        ToolPresentation::Execute { label, .. } if is_mcp_tool_label(label.as_str()) => {
            ToolFamily::Mcp
        }
        ToolPresentation::Execute { .. } => ToolFamily::Shell,
        ToolPresentation::Subagent { .. } => ToolFamily::Subagents,
        ToolPresentation::Mcp { .. } => ToolFamily::Mcp,
        ToolPresentation::Other { label, .. } if is_mcp_tool_label(label.as_str()) => {
            ToolFamily::Mcp
        }
        ToolPresentation::Think { .. }
        | ToolPresentation::SwitchMode { .. }
        | ToolPresentation::Other { .. } => ToolFamily::Other,
    }
}

pub(super) struct ToolRunGroup<'a> {
    pub family: ToolFamily,
    pub items: Vec<&'a ItemProjection>,
}

/// Groups consecutive tool-call items belonging to the same family while preserving order
/// (including consecutive shell commands into `"Ran N commands"`). Artifact mutations always stay
/// standalone so each renders its own clickable summary card.
pub(super) fn group_tool_runs<'a>(items: &[&'a ItemProjection]) -> Vec<ToolRunGroup<'a>> {
    let mut groups: Vec<ToolRunGroup<'a>> = Vec::new();
    for &item in items {
        let ItemContent::ToolCall { presentation, .. } = &item.content else {
            continue;
        };
        let fam = tool_family(presentation);
        if fam != ToolFamily::Artifact
            && let Some(last) = groups.last_mut()
            && last.family == fam
        {
            last.items.push(item);
            continue;
        }
        groups.push(ToolRunGroup {
            family: fam,
            items: vec![item],
        });
    }
    groups
}

/// `Read 4 files`, or `Reading 4 files…` while the tools run.
pub(super) fn group_summary_label(group: &ToolRunGroup<'_>, live: bool) -> String {
    let in_state = |state| {
        let items = group.items.iter();
        items.filter(|item| item.tool_state == Some(state)).count()
    };
    if in_state(ToolState::WaitingForApproval) > 0 {
        return "Waiting for approval".to_owned();
    }
    let declined = in_state(ToolState::Declined);
    if live {
        return format!("{}…", family_line(group.family, &group.items, true));
    }
    if declined == 0 {
        return family_line(group.family, &group.items, false);
    }
    if declined == group.items.len() {
        return format!("{declined} requests declined");
    }
    let done = group.items.iter().copied();
    let done: Vec<_> = done
        .filter(|item| item.tool_state != Some(ToolState::Declined))
        .collect();
    let done = family_line(group.family, &done, false);
    format!("{done}, {declined} declined")
}

fn family_line(family: ToolFamily, items: &[&ItemProjection], live: bool) -> String {
    let (running, ran, noun) = match family {
        ToolFamily::Explored if !live => return explored_line(items),
        ToolFamily::Web if live => return format!("Searching the web ({})", items.len()),
        ToolFamily::Web if items.len() == 1 => return "Searched the web".to_owned(),
        ToolFamily::Web => return format!("Searched the web ({})", items.len()),
        ToolFamily::Edited => ("Editing", "Edited", "file"),
        ToolFamily::Explored => ("Exploring", "Explored", "file"),
        ToolFamily::Shell => ("Running", "Ran", "command"),
        ToolFamily::Subagents => ("Running", "Ran", "subagent"),
        ToolFamily::Mcp => ("Calling", "Called", "MCP tool"),
        ToolFamily::Other | ToolFamily::Artifact => ("Running", "Ran", "tool"),
    };
    let count = if family == ToolFamily::Subagents {
        distinct_subagents(items)
    } else {
        items.len()
    };
    let verb = if live { running } else { ran };
    format!("{verb} {}", counted(count, noun))
}

fn explored_line(items: &[&ItemProjection]) -> String {
    let is_search = |item: &&&ItemProjection| {
        let ItemContent::ToolCall { presentation, .. } = &item.content else {
            return false;
        };
        matches!(presentation, ToolPresentation::Search { .. })
    };
    let searches = items.iter().filter(is_search).count();
    match (items.len() - searches, searches) {
        (0, 1) => "Searched workspace (1 query)".to_owned(),
        (0, searches) => format!("Searched workspace ({searches} queries)"),
        (reads, 0) => format!("Read {}", counted(reads, "file")),
        (reads, _) => format!("Read {}, searched workspace", counted(reads, "file")),
    }
}

fn distinct_subagents(items: &[&ItemProjection]) -> usize {
    let ids = items.iter().map(|item| match &item.content {
        ItemContent::ToolCall {
            presentation:
                ToolPresentation::Subagent {
                    activity_id: Some(id),
                    ..
                },
            ..
        } => id.as_str(),
        _ => item.id.as_str(),
    });
    ids.collect::<HashSet<_>>().len()
}

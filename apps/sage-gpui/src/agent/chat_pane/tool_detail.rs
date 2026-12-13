//! Tool label/path formatting helpers and shared expandable Input / Output detail drawer.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, v_flex};
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::display_prefs::{default_shell_expanded, toggle_disclosure};
use super::tool_rows::ToolRowEnv;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

/// Default disclosure state for a tool item: shell commands obey `TranscriptDisplayPrefs`,
/// while all other tools stay collapsed by default (including failed tools, keeping full error
/// details calmly tucked inside the expandable drawer).
pub(super) fn default_tool_expanded(
    presentation: &ToolPresentation,
    _tool_state: Option<ToolState>,
    prefs: TranscriptDisplayPrefs,
) -> bool {
    match presentation {
        ToolPresentation::Execute { label, .. } if !is_mcp_tool_label(label.as_str()) => {
            default_shell_expanded(prefs)
        }
        _ => false,
    }
}

/// Renders the expand/collapse chevron for a tool row's Input/Output drawer.
pub(super) fn render_io_chevron(
    id: &str,
    env: &ToolRowEnv<'_>,
    separate_button: bool,
) -> AnyElement {
    let chev = Icon::new(if env.detail_expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    })
    .size(px(11.0))
    .text_color(env.palette.text_dim);
    if !separate_button {
        return chev.into_any_element();
    }
    let hover = env.palette.row_hover;
    let toggle_pane = env.pane.clone();
    let toggle_key = env.toggle_key();
    let default_open = env.detail_default_expanded;
    div()
        .id(SharedString::from(format!("{id}-io")))
        .size(px(18.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            toggle_pane.update(cx, |this, cx| {
                toggle_disclosure(&mut this.shell_overrides, &toggle_key, default_open);
                cx.notify();
            });
        })
        .child(chev)
        .into_any_element()
}

/// Makes a stateful tool row toggle its Input/Output drawer on click when `expandable`.
pub(super) fn attach_io_toggle(
    row: gpui::Stateful<gpui::Div>,
    expandable: bool,
    env: &ToolRowEnv<'_>,
) -> gpui::Stateful<gpui::Div> {
    let hover = env.palette.row_hover;
    let toggle_pane: Entity<ChatPane> = env.pane.clone();
    let toggle_key = env.toggle_key();
    let default_open = env.detail_default_expanded;
    row.when(expandable, |r| {
        r.cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                toggle_pane.update(cx, |this, cx| {
                    toggle_disclosure(&mut this.shell_overrides, &toggle_key, default_open);
                    cx.notify();
                });
            })
            .child(
                Icon::new(if env.detail_expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(11.0))
                .text_color(env.palette.text_dim),
            )
    })
}

/// Wraps a tool row with its expanded Input/Output drawer when expanded and non-empty.
pub(super) fn wrap_with_io_drawer(
    row: gpui::Stateful<gpui::Div>,
    input: Option<&str>,
    output: Option<&str>,
    failed: bool,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let has_io = input.is_some() || output.is_some();
    if has_io && env.detail_expanded {
        v_flex()
            .gap(px(3.0))
            .child(row)
            .child(render_tool_io_drawer(input, output, failed, env.palette))
            .into_any_element()
    } else {
        row.into_any_element()
    }
}

use super::format::is_mcp_tool_label;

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
    if short.chars().count() > 100 {
        let clipped: String = short.chars().take(99).collect();
        format!("{clipped}…")
    } else {
        short
    }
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

/// Extracts the best concise file target path from `resources` (including `Unavailable` entries)
/// or, when absent, from `input_summary`.
pub fn extract_file_target_hint(
    resources: &[SafeResourceLocation],
    input_summary: Option<&str>,
) -> Option<String> {
    for loc in resources {
        match loc {
            SafeResourceLocation::Resource { resource } => {
                let p = resource.relative_path.as_str().trim();
                if !p.is_empty() {
                    return Some(p.to_owned());
                }
            }
            SafeResourceLocation::Unavailable {
                display_resource: Some(r),
                ..
            } => {
                let p = r.relative_path.as_str().trim();
                if !p.is_empty() {
                    return Some(p.to_owned());
                }
            }
            SafeResourceLocation::Unavailable { label, .. } => {
                let l = label.as_str().trim();
                if !l.is_empty() {
                    return Some(concise_path_display(l));
                }
            }
        }
    }
    input_summary.and_then(extract_path_from_input)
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

/// Formats a file tool display line (`Read`, `Edit`, `Delete`, `Move`, `ImageView`) so generic
/// labels like `"Read file"` always include the concise target path when available.
pub fn format_file_tool_display(
    label: &str,
    verb: &str,
    resources: &[SafeResourceLocation],
    input_summary: Option<&str>,
) -> String {
    if let Some(path) = extract_file_target_hint(resources, None) {
        return format!("{verb} {path}");
    }
    let trimmed = label.trim();
    if is_generic_file_label(trimmed) {
        if let Some(path) = extract_file_target_hint(&[], input_summary) {
            return format!("{verb} {path}");
        }
        return if trimmed.is_empty() {
            verb.to_owned()
        } else {
            trimmed.to_owned()
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    let has_verb = [
        "read ",
        "reading ",
        "edit ",
        "edited ",
        "editing ",
        "write ",
        "wrote ",
        "writing ",
        "created ",
        "delete ",
        "deleted ",
        "deleting ",
        "move ",
        "moved ",
        "moving ",
        "view ",
        "viewed ",
        "viewing ",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix));
    if has_verb {
        trimmed.to_owned()
    } else {
        format!("{verb} {trimmed}")
    }
}

const MAX_TOOL_DETAIL_CHARS: usize = 1200;

fn bound_detail_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_TOOL_DETAIL_CHARS {
        let mut clipped: String = trimmed.chars().take(MAX_TOOL_DETAIL_CHARS).collect();
        clipped.push_str("\n…");
        clipped
    } else {
        trimmed.to_owned()
    }
}

/// Renders an expandable Linear-styled Input / Output detail drawer beneath a tool row.
pub(super) fn render_tool_io_drawer(
    input: Option<&str>,
    output: Option<&str>,
    failed: bool,
    palette: &SagePalette,
) -> AnyElement {
    let clean_in = input.map(str::trim).filter(|s| !s.is_empty());
    let clean_out = output.map(str::trim).filter(|s| !s.is_empty());
    let mut drawer = v_flex()
        .ml(px(14.0))
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(if failed {
            palette.danger.opacity(0.25)
        } else {
            palette.hairline
        });
    if let Some(inp) = clean_in {
        drawer = drawer.child(
            v_flex()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_dim)
                        .child("Input"),
                )
                .child(
                    div()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .whitespace_normal()
                        .text_color(palette.text_secondary)
                        .child(bound_detail_text(inp)),
                ),
        );
    }
    if let Some(out) = clean_out {
        drawer = drawer.child(
            v_flex()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if failed {
                            palette.danger.opacity(0.78)
                        } else {
                            palette.text_dim
                        })
                        .child(if failed { "Error" } else { "Output" }),
                )
                .child(
                    div()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .whitespace_normal()
                        .text_color(if failed {
                            palette.text_secondary
                        } else {
                            palette.text_muted
                        })
                        .child(bound_detail_text(out)),
                ),
        );
    }
    drawer.into_any_element()
}

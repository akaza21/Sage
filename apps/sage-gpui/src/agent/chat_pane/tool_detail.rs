//! Tool label/path formatting helpers and shared expandable Input / Output detail drawer.

use gpui::{AnyElement, Div, FontWeight, Hsla, SharedString, Stateful, div, prelude::*, px};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;

use super::display_prefs::{ToolRowEnv, toggle_disclosure};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::fold_icon;

/// The trimmed text, if there is any.
pub(super) fn filled(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

pub(super) fn tool_row_shell(id: SharedString, icon: Icon) -> Stateful<Div> {
    h_flex()
        .id(id)
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .child(icon)
}

pub(super) fn tool_row(id: String, icon: AssetIcon, env: &ToolRowEnv<'_>) -> Stateful<Div> {
    let muted = env.palette.text_muted;
    let icon = Icon::new(icon).size(px(12.5));
    tool_row_shell(id.into(), icon.text_color(env.state_color(muted, muted)))
}

/// Renders the expand/collapse chevron for a tool row's Input/Output drawer.
pub(super) fn render_io_chevron(
    id: &str,
    env: &ToolRowEnv<'_>,
    separate_button: bool,
) -> AnyElement {
    let chevron = fold_icon(env.detail_expanded)
        .size(px(11.0))
        .text_color(env.palette.text_dim);
    if !separate_button {
        return chevron.into_any_element();
    }
    let toggle = toggle_io(env);
    let hover = env.palette.row_hover;
    div()
        .id(SharedString::from(format!("{id}-io")))
        .size(px(18.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            toggle(cx);
        })
        .child(chevron)
        .into_any_element()
}

fn toggle_io(env: &ToolRowEnv<'_>) -> impl Fn(&mut App) + use<> {
    let (pane, key) = (env.pane.clone(), env.toggle_key());
    let default_open = env.detail_default_expanded;
    move |cx| {
        pane.update(cx, |this, cx| {
            toggle_disclosure(&mut this.shell_overrides, &key, default_open);
            cx.notify();
        });
    }
}

/// Opens and closes the Input/Output drawer when `row` is clicked.
pub(super) fn toggles_io(row: Stateful<Div>, env: &ToolRowEnv<'_>) -> Stateful<Div> {
    let (hover, toggle) = (env.palette.row_hover, toggle_io(env));
    row.cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(move |_, _, cx| toggle(cx))
}

/// Makes a row with an input or output open them below itself.
pub(super) fn wrap_with_io_drawer(
    row: Stateful<Div>,
    input: Option<&str>,
    output: Option<&str>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    if input.is_none() && output.is_none() {
        return row.into_any_element();
    }
    let row = toggles_io(row, env).child(render_io_chevron("", env, false));
    if !env.detail_expanded {
        return row.into_any_element();
    }
    v_flex()
        .gap(px(3.0))
        .child(row)
        .child(render_tool_io_drawer(
            input,
            output,
            env.has_failed(),
            env.palette,
        ))
        .into_any_element()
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
                if l.contains(['/', '\\']) {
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
    let rest = match trimmed.split_once(' ') {
        Some((first, rest)) if is_file_verb(first) => rest,
        _ => trimmed,
    };
    format!("{verb} {rest}")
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
    let section = |title: &'static str, title_color: Hsla, text: &str, text_color: Hsla| {
        v_flex()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(title_color)
                    .child(title),
            )
            .child(
                div()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.5))
                    .line_height(px(17.0))
                    .whitespace_normal()
                    .text_color(text_color)
                    .child(bound_detail_text(text)),
            )
    };
    let (dim, secondary) = (palette.text_dim, palette.text_secondary);
    let (border, output_title, title_color, output_color) = if failed {
        let danger = palette.danger;
        (
            danger.opacity(0.25),
            "Error",
            danger.opacity(0.78),
            secondary,
        )
    } else {
        (palette.hairline, "Output", dim, palette.text_muted)
    };
    v_flex()
        .ml(px(14.0))
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(border)
        .children(filled(input).map(|input| section("Input", dim, input, secondary)))
        .children(filled(output).map(|text| section(output_title, title_color, text, output_color)))
        .into_any_element()
}

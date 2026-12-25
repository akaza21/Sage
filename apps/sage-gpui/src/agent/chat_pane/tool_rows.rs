//! Clickable Read/Edit/Search rows, structured MCP/Web rows, and Shell helpers with live shimmer.

use gpui::{AnyElement, ParentElement, SharedString, Styled, div, prelude::*, px};
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;

use super::display_prefs::ToolRowEnv;
use super::tool_detail::{
    filled, render_io_chevron, render_tool_io_drawer, toggles_io, tool_row_shell,
};
use super::tool_extra::{extract_resources, render_extra_resources};
use super::tool_wording::{file_tool_line, tool_state_word};

/// Resolves the canonical `(header_label, drawer_input)` pair for an Execute row so non-MCP
/// shell headers and expanded Input always show the same unescaped command.
pub fn effective_shell_command_and_input<'a>(
    display_command: Option<&'a str>,
    label: &'a str,
    input: Option<&'a str>,
) -> (std::borrow::Cow<'a, str>, Option<std::borrow::Cow<'a, str>>) {
    let header = effective_shell_label(display_command, label, input);
    let drawer_input = if super::format::is_mcp_tool_label(label) {
        input.map(sage_acp_core::collapse_windows_path_backslashes)
    } else {
        Some(header.clone())
    };
    (header, drawer_input)
}

/// Resolves the single canonical unescaped shell command shown in both the header and drawer.
///
/// Prefers `display_command` (typed Execute detail), then the sanitized `input_summary`
/// (which already unescapes Windows backslashes and normalizes paths so header and Input never
/// disagree), and falls back to `label` with Windows doubled backslashes collapsed.
pub fn effective_shell_label<'a>(
    display_command: Option<&'a str>,
    label: &'a str,
    input: Option<&'a str>,
) -> std::borrow::Cow<'a, str> {
    let pick = display_command
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if super::format::is_mcp_tool_label(label) {
                None
            } else {
                input.map(str::trim).filter(|s| !s.is_empty())
            }
        })
        .unwrap_or_else(|| label.trim());
    let cleaned = if super::format::is_mcp_tool_label(label) {
        pick
    } else {
        super::format::strip_leading_shell_prompt(pick)
    };
    sage_acp_core::collapse_windows_path_backslashes(cleaned)
}

pub(super) fn effective_search_query<'a>(query: &'a str, input: Option<&'a str>) -> &'a str {
    let generic = matches!(
        query.trim().to_ascii_lowercase().as_str(),
        "" | "search" | "search tool" | "search files" | "searched files" | "find"
    );
    if generic {
        input.filter(|s| !s.trim().is_empty()).unwrap_or(query)
    } else {
        query
    }
}

/// A word at the end of a row, such as `failed`, `ok` or how far the tool has come.
pub(super) fn render_tail(word: &str, env: &ToolRowEnv<'_>) -> impl IntoElement + use<> {
    let palette = env.palette;
    div()
        .flex_shrink_0()
        .text_size(px(10.5))
        .text_color(env.state_color(palette.success, palette.text_dim))
        .child(word.to_owned())
}

pub(super) fn render_file_tool_row(
    id: String,
    presentation: &ToolPresentation,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let muted = env.palette.text_muted;
    let (icon, done) = match presentation {
        ToolPresentation::Read { .. } | ToolPresentation::List { .. } => (AssetIcon::Eye, muted),
        ToolPresentation::ImageView { .. } => (AssetIcon::Images, muted),
        _ => (AssetIcon::FileDiff, env.palette.success),
    };
    let text = file_tool_line(presentation, env.tool_state, env.input_summary).unwrap_or_default();
    let word = tool_state_word(env.tool_state)
        .filter(|_| env.tool_state != Some(ToolState::WaitingForApproval));
    let icon = Icon::new(icon)
        .size(px(12.5))
        .text_color(env.quiet_color(done));
    let extras = extract_resources(resources).len().saturating_sub(1);
    let note = (extras > 0).then(|| format!("+{extras} more"));
    render_resource_row(id, icon, &text, word, note, resources, env)
}

pub(super) fn render_search_row(
    id: String,
    label: &str,
    query: &str,
    resources: &[SafeResourceLocation],
    match_count: Option<u32>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let mut text = filled(Some(query)).unwrap_or(label).to_owned();
    if env.is_live() {
        text.insert_str(0, "Searching ");
    }
    let icon = Icon::new(IconName::Search)
        .size(px(12.0))
        .text_color(env.quiet_color(env.palette.text_muted));
    let word = tool_state_word(env.tool_state);
    let matches = match_count.map(|count| format!("{count} matches"));
    render_resource_row(id, icon, &text, word, matches, resources, env)
}

/// A row about files: a click opens the first one, and the others follow below it.
fn render_resource_row(
    id: String,
    icon: Icon,
    text: &str,
    word: Option<&str>,
    note: Option<String>,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let files = extract_resources(resources);
    let (first, extras) = match files.split_first() {
        Some((first, extras)) => (Some(first.clone()), extras),
        None => (None, &[][..]),
    };
    let (input, output) = (filled(env.input_summary), filled(env.output_summary));
    let has_io = input.is_some() || output.is_some();
    let opens_file = first.is_some();
    let row = tool_row_shell(SharedString::from(id.clone()), icon)
        .child(
            env.moving_text(text, env.text_color())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0)),
        )
        .children(word.map(|word| render_tail(word, env)))
        .children(note.map(|note| {
            div()
                .flex_shrink_0()
                .text_size(px(10.5))
                .text_color(env.palette.text_dim)
                .child(note)
        }))
        .when(has_io, |row| {
            row.child(render_io_chevron(&id, env, opens_file))
        });
    let row = match first {
        Some(file) => {
            let (state, hover) = (env.state.clone(), env.palette.row_hover);
            row.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| s.open_file_in_editor(file.clone(), cx));
                })
        }
        None if has_io => toggles_io(row, env),
        None => row,
    };
    let show_drawer = has_io && env.detail_expanded;
    if extras.is_empty() && !show_drawer {
        return row.into_any_element();
    }
    v_flex()
        .gap(px(3.0))
        .child(row)
        .when(!extras.is_empty(), |column| {
            column.child(render_extra_resources(&id, extras, env.state, env.palette))
        })
        .when(show_drawer, |column| {
            column.child(render_tool_io_drawer(
                input,
                output,
                env.has_failed(),
                env.palette,
            ))
        })
        .into_any_element()
}

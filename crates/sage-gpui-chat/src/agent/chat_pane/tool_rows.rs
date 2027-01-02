//! The rows of tools that read, change or search files.

use gpui::{AnyElement, ParentElement, SharedString, Styled, div, prelude::*, px};
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;

use super::tool_detail::{ToolRow, filled};
use super::tool_extra::{extract_resources, render_extra_resources};
use super::tool_wording::{file_tool_line, tool_state_word};
use sage_gpui_core::theme::ui_px;

fn effective_search_query<'a>(query: &'a str, input: Option<&'a str>) -> &'a str {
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
pub(super) fn render_tail(word: &str, row: &ToolRow<'_>) -> impl IntoElement + use<> {
    let palette = row.palette;
    div()
        .flex_shrink_0()
        .text_size(ui_px(10.5))
        .text_color(row.state_color(palette.success, palette.text_dim))
        .child(word.to_owned())
}

pub(super) fn render_file_tool_row(
    presentation: &ToolPresentation,
    resources: &[SafeResourceLocation],
    row: &ToolRow<'_>,
) -> AnyElement {
    let muted = row.palette.text_muted;
    let (icon, done) = match presentation {
        ToolPresentation::Read { .. } | ToolPresentation::List { .. } => (AssetIcon::Eye, muted),
        ToolPresentation::ImageView { .. } => (AssetIcon::Images, muted),
        _ => (AssetIcon::FileDiff, row.palette.success),
    };
    let text = file_tool_line(presentation, row.item.tool_state, row.input).unwrap_or_default();
    let word = tool_state_word(row.item.tool_state)
        .filter(|_| row.item.tool_state != Some(ToolState::WaitingForApproval));
    let icon = Icon::new(icon)
        .size(px(12.5))
        .text_color(row.quiet_color(done));
    let extras = extract_resources(resources).len().saturating_sub(1);
    let note = (extras > 0).then(|| format!("+{extras} more"));
    render_resource_row("file", icon, &text, word, note, resources, row)
}

pub(super) fn render_search_row(
    label: &str,
    query: &str,
    resources: &[SafeResourceLocation],
    match_count: Option<u32>,
    row: &ToolRow<'_>,
) -> AnyElement {
    let query = effective_search_query(query, row.input);
    let mut text = filled(Some(query)).unwrap_or(label).to_owned();
    if row.is_live() {
        text.insert_str(0, "Searching ");
    }
    let icon = Icon::new(IconName::Search)
        .size(px(12.0))
        .text_color(row.quiet_color(row.palette.text_muted));
    let word = tool_state_word(row.item.tool_state);
    let matches = match_count.map(|count| format!("{count} matches"));
    render_resource_row("srch", icon, &text, word, matches, resources, row)
}

/// A row about files: a click opens the first one, and the others follow below it.
fn render_resource_row(
    kind: &str,
    icon: Icon,
    text: &str,
    word: Option<&str>,
    note: Option<String>,
    resources: &[SafeResourceLocation],
    row: &ToolRow<'_>,
) -> AnyElement {
    let mut files = extract_resources(resources).into_iter();
    let (first, extras) = (files.next(), files.as_slice());
    let (input, output) = (filled(row.input), filled(row.output));
    let has_io = input.is_some() || output.is_some();
    let line = row
        .line(kind, icon)
        .child(
            row.moving_text(text, row.text_color())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_px(12.0)),
        )
        .children(word.map(|word| render_tail(word, row)))
        .children(note.map(|note| {
            div()
                .flex_shrink_0()
                .text_size(ui_px(10.5))
                .text_color(row.palette.text_dim)
                .child(note)
        }));
    let line = match first {
        Some(file) => {
            let button = has_io.then(|| {
                let button = div()
                    .id(SharedString::from(format!("{}-io", row.id(kind))))
                    .size(px(18.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(|_, _, cx| cx.stop_propagation());
                row.opens_io(button).child(row.chevron())
            });
            let (state, hover) = (row.ctx.pane_ref.state.clone(), row.palette.row_hover);
            line.children(button)
                .cursor_pointer()
                .hover(move |line| line.bg(hover))
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| s.open_file_in_editor(file.clone(), cx));
                })
        }
        None if has_io => row.opens_io(line).child(row.chevron()),
        None => line,
    };
    let drawer = (has_io && row.is_open).then(|| row.drawer(input, output));
    v_flex()
        .gap(px(3.0))
        .child(line)
        .when(!extras.is_empty(), |column| {
            column.child(render_extra_resources(&row.id(kind), extras, row))
        })
        .children(drawer)
        .into_any_element()
}

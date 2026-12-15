//! Clickable Read/Edit/Search rows, structured MCP/Web rows, and Shell helpers with live shimmer.

use gpui::{
    AnyElement, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_domain::resource::ResourceRef;

use super::display_prefs::{ToolRowEnv, is_tool_live, toggle_disclosure};
use super::shimmer::render_shimmer_text;
use super::tool_detail::{format_file_tool_display, render_io_chevron, render_tool_io_drawer};
use super::tool_extra::{extract_resources, render_extra_resources};
use crate::theme::SagePalette;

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

pub(super) fn shimmer_glow(palette: &SagePalette) -> Hsla {
    if palette.is_dark {
        gpui::hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    }
}

fn render_file_tool_row(
    id: String,
    icon: AssetIcon,
    icon_color: Hsla,
    display: &str,
    all_res: &[ResourceRef],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let first_res = all_res.first().cloned();
    let extras = all_res.get(1..).unwrap_or(&[]);
    let live = is_tool_live(env.tool_state);
    let failed = env.tool_state == Some(ToolState::Failed);
    let hover = env.palette.row_hover;
    let (editor_st, editor_res) = (env.state.clone(), first_res.clone());
    let has_io = env.input_summary.is_some_and(|s| !s.trim().is_empty())
        || env.output_summary.is_some_and(|s| !s.trim().is_empty());
    let (row_toggle_pane, row_toggle_key, default_open) = (
        env.pane.clone(),
        env.toggle_key(),
        env.detail_default_expanded,
    );
    let row_toggles = first_res.is_none() && has_io;
    let base_color = if live {
        env.palette.text_muted
    } else {
        env.palette.text_secondary
    };
    let row = h_flex()
        .id(SharedString::from(id.clone()))
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .when(first_res.is_some(), |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    if let Some(res) = editor_res.clone() {
                        editor_st.update(cx, |s, cx| s.open_file_in_editor(res, cx));
                    }
                })
        })
        .when(row_toggles, |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    row_toggle_pane.update(cx, |this, cx| {
                        toggle_disclosure(&mut this.shell_overrides, &row_toggle_key, default_open);
                        cx.notify();
                    });
                })
        })
        .child(Icon::new(icon).size(px(12.5)).text_color(icon_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(base_color)
                .child(render_shimmer_text(
                    display,
                    live,
                    env.shimmer_phase,
                    base_color,
                    shimmer_glow(env.palette),
                )),
        )
        .when(failed, |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(env.palette.danger.opacity(0.75))
                    .child("failed"),
            )
        })
        .when(!extras.is_empty(), |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(env.palette.text_dim)
                    .child(format!("+{} more", extras.len())),
            )
        })
        .when(has_io, |r| {
            r.child(render_io_chevron(&id, env, first_res.is_some()))
        });
    let show_drawer = has_io && env.detail_expanded;
    if extras.is_empty() && !show_drawer {
        return row.into_any_element();
    }
    v_flex()
        .gap(px(3.0))
        .child(row)
        .when(!extras.is_empty(), |col| {
            col.child(render_extra_resources(&id, extras, env.state, env.palette))
        })
        .when(show_drawer, |col| {
            col.child(render_tool_io_drawer(
                env.input_summary,
                env.output_summary,
                failed,
                env.palette,
            ))
        })
        .into_any_element()
}

pub(super) fn render_read_row(
    id: String,
    label: &str,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let all_res = extract_resources(resources);
    let live = is_tool_live(env.tool_state);
    let display = format_file_tool_display(
        label,
        if live { "Reading" } else { "Read" },
        resources,
        env.input_summary,
    );
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Failed) => env.palette.danger.opacity(0.75),
        _ => env.palette.text_muted,
    };
    render_file_tool_row(id, AssetIcon::Eye, icon_color, &display, &all_res, env)
}

pub(super) fn render_edit_row(
    id: String,
    verbs: (&'static str, &'static str),
    label: &str,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let (verb, live_verb) = verbs;
    let all_res = extract_resources(resources);
    let live = is_tool_live(env.tool_state);
    let display = format_file_tool_display(
        label,
        if live { live_verb } else { verb },
        resources,
        env.input_summary,
    );
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Completed) => env.palette.success,
        Some(ToolState::Failed) => env.palette.danger.opacity(0.75),
        _ => env.palette.text_muted,
    };
    render_file_tool_row(id, AssetIcon::FileDiff, icon_color, &display, &all_res, env)
}

pub(super) fn render_image_view_row(
    id: String,
    label: &str,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let all_res = extract_resources(resources);
    let live = is_tool_live(env.tool_state);
    let fallback_label = if label.trim().is_empty() {
        if live {
            "Viewing image"
        } else {
            "Viewed image"
        }
    } else {
        label
    };
    let display = format_file_tool_display(
        fallback_label,
        if live { "Viewing" } else { "Viewed" },
        resources,
        env.input_summary,
    );
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Failed) => env.palette.danger.opacity(0.75),
        _ => env.palette.text_muted,
    };
    render_file_tool_row(id, AssetIcon::Images, icon_color, &display, &all_res, env)
}

pub(super) fn render_search_row(
    id: String,
    label: &str,
    query: &str,
    resources: &[SafeResourceLocation],
    match_count: Option<u32>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let all_res = extract_resources(resources);
    let first_res = all_res.first().cloned();
    let extras = all_res.get(1..).unwrap_or(&[]);
    let palette = env.palette;
    let hover = palette.row_hover;
    let (editor_st, editor_res) = (env.state.clone(), first_res.clone());
    let raw = if !query.trim().is_empty() {
        query
    } else {
        label
    };
    let live = is_tool_live(env.tool_state);
    let failed = env.tool_state == Some(ToolState::Failed);
    let text = if live {
        format!("Searching {raw}")
    } else {
        raw.to_owned()
    };
    let base_color = if live {
        palette.text_muted
    } else {
        palette.text_secondary
    };

    let has_io = env.input_summary.is_some_and(|s| !s.trim().is_empty())
        || env.output_summary.is_some_and(|s| !s.trim().is_empty());
    let (row_toggle_pane, row_toggle_key, default_open) = (
        env.pane.clone(),
        env.toggle_key(),
        env.detail_default_expanded,
    );
    let row_toggles = first_res.is_none() && has_io;
    let row = h_flex()
        .id(SharedString::from(id.clone()))
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .when(first_res.is_some(), |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    if let Some(res) = editor_res.clone() {
                        editor_st.update(cx, |s, cx| s.open_file_in_editor(res, cx));
                    }
                })
        })
        .when(row_toggles, |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    row_toggle_pane.update(cx, |this, cx| {
                        toggle_disclosure(&mut this.shell_overrides, &row_toggle_key, default_open);
                        cx.notify();
                    });
                })
        })
        .child(
            Icon::new(IconName::Search)
                .size(px(12.0))
                .text_color(if failed {
                    palette.danger.opacity(0.75)
                } else if live {
                    palette.accent
                } else {
                    palette.text_muted
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(base_color)
                .child(render_shimmer_text(
                    &text,
                    live,
                    env.shimmer_phase,
                    base_color,
                    shimmer_glow(palette),
                )),
        )
        .when(failed, |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.danger.opacity(0.75))
                    .child("failed"),
            )
        })
        .when_some(match_count, |r, n| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(format!("{n} matches")),
            )
        })
        .when(has_io, |r| {
            r.child(render_io_chevron(&id, env, first_res.is_some()))
        });
    let show_drawer = has_io && env.detail_expanded;
    if extras.is_empty() && !show_drawer {
        return row.into_any_element();
    }
    v_flex()
        .gap(px(3.0))
        .child(row)
        .when(!extras.is_empty(), |col| {
            col.child(render_extra_resources(&id, extras, env.state, palette))
        })
        .when(show_drawer, |col| {
            col.child(render_tool_io_drawer(
                env.input_summary,
                env.output_summary,
                failed,
                palette,
            ))
        })
        .into_any_element()
}

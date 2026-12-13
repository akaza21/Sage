//! Clickable Read/Edit/Search rows, structured MCP/Web rows, and Shell helpers with live shimmer.

use gpui::{
    AnyElement, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_domain::resource::ResourceRef;

use super::shimmer::render_shimmer_text;
use super::tool_extra::{extract_resources, render_extra_resources, render_tool_output_summary};
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

pub(super) fn is_tool_live(state: Option<ToolState>) -> bool {
    matches!(state, Some(ToolState::InProgress | ToolState::Pending))
}

pub(super) fn effective_shell_label<'a>(label: &'a str, input: Option<&'a str>) -> &'a str {
    let generic = matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "" | "shell command"
            | "command"
            | "command tool"
            | "run"
            | "run command"
            | "bash"
            | "powershell"
            | "terminal"
    );
    if generic {
        input.filter(|s| !s.trim().is_empty()).unwrap_or(label)
    } else {
        label
    }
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

pub(super) struct ToolRowEnv<'a> {
    pub tool_state: Option<ToolState>,
    pub output_summary: Option<&'a str>,
    pub shimmer_phase: f32,
    pub state: &'a Entity<WorkbenchState>,
    pub palette: &'a SagePalette,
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
    let (peek_st, peek_res) = (env.state.clone(), first_res.clone());
    let base_color = if failed {
        env.palette.danger
    } else if live {
        env.palette.text_muted
    } else {
        env.palette.text_body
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
                    if let Some(res) = peek_res.clone() {
                        peek_st.update(cx, |s, cx| s.peek_file_in_right_pane(res, cx));
                    }
                })
        })
        .child(Icon::new(icon).size(px(12.5)).text_color(icon_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .text_color(base_color)
                .child(render_shimmer_text(
                    display,
                    live,
                    env.shimmer_phase,
                    base_color,
                    shimmer_glow(env.palette),
                )),
        )
        .when(!extras.is_empty(), |r| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(env.palette.text_dim)
                    .child(format!("+{} more", extras.len())),
            )
        });
    let err_sum = failed
        .then_some(env.output_summary.filter(|s| !s.trim().is_empty()))
        .flatten();
    if extras.is_empty() && err_sum.is_none() {
        return row.into_any_element();
    }
    v_flex()
        .gap(px(3.0))
        .child(row)
        .when(!extras.is_empty(), |col| {
            col.child(render_extra_resources(&id, extras, env.state, env.palette))
        })
        .when_some(err_sum, |col, sum| {
            col.child(render_tool_output_summary(sum, true, env.palette))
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
    let display = match all_res.first().map(|r| r.relative_path.as_str()) {
        Some(path) if live => format!("Reading {path}"),
        Some(path) => format!("Read {path}"),
        None => format_file_label(label, if live { "Reading" } else { "Read" }),
    };
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Failed) => env.palette.danger,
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
    let display = match all_res.first().map(|r| r.relative_path.as_str()) {
        Some(path) if live => format!("{live_verb} {path}"),
        Some(path) => format!("{verb} {path}"),
        None => format_file_label(label, if live { live_verb } else { verb }),
    };
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Completed) => env.palette.success,
        Some(ToolState::Failed) => env.palette.danger,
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
    let display = match all_res.first().map(|r| r.relative_path.as_str()) {
        Some(path) if live => format!("Viewing {path}"),
        Some(path) => format!("Viewed {path}"),
        None if !label.trim().is_empty() => label.to_owned(),
        None if live => "Viewing image".to_owned(),
        None => "Viewed image".to_owned(),
    };
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Failed) => env.palette.danger,
        _ => env.palette.text_muted,
    };
    render_file_tool_row(id, AssetIcon::Images, icon_color, &display, &all_res, env)
}

fn format_file_label(label: &str, verb: &str) -> String {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return verb.to_owned();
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
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix));
    if has_verb {
        trimmed.to_owned()
    } else {
        format!("{verb} {trimmed}")
    }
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
    let (peek_st, peek_res) = (env.state.clone(), first_res.clone());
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
    let base_color = if failed {
        palette.danger
    } else if live {
        palette.text_muted
    } else {
        palette.text_body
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
                    if let Some(res) = peek_res.clone() {
                        peek_st.update(cx, |s, cx| s.peek_file_in_right_pane(res, cx));
                    }
                })
        })
        .child(
            Icon::new(IconName::Search)
                .size(px(12.0))
                .text_color(if failed {
                    palette.danger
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
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .text_color(base_color)
                .child(render_shimmer_text(
                    &text,
                    live,
                    env.shimmer_phase,
                    base_color,
                    shimmer_glow(palette),
                )),
        )
        .when_some(match_count, |r, n| {
            r.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(format!("{n} matches")),
            )
        });
    let err_sum = failed
        .then_some(env.output_summary.filter(|s| !s.trim().is_empty()))
        .flatten();
    if extras.is_empty() && err_sum.is_none() {
        return row.into_any_element();
    }
    v_flex()
        .gap(px(3.0))
        .child(row)
        .when(!extras.is_empty(), |col| {
            col.child(render_extra_resources(&id, extras, env.state, palette))
        })
        .when_some(err_sum, |col, sum| {
            col.child(render_tool_output_summary(sum, true, palette))
        })
        .into_any_element()
}

//! Clickable Read/Edit/Search rows, structured MCP/Web rows, and Shell helpers with live shimmer.

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_domain::resource::ResourceRef;

use super::shimmer::render_shimmer_text;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

pub(super) fn is_tool_live(state: Option<ToolState>) -> bool {
    matches!(state, Some(ToolState::InProgress | ToolState::Pending))
}

fn shimmer_glow(palette: &SagePalette) -> Hsla {
    if palette.is_dark {
        gpui::hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    }
}

fn first_resource(resources: &[SafeResourceLocation]) -> Option<ResourceRef> {
    resources.iter().find_map(|loc| match loc {
        SafeResourceLocation::Resource { resource } => Some(ResourceRef {
            root_id: resource.root_id.as_str().to_owned(),
            relative_path: resource.relative_path.as_str().to_owned(),
        }),
        SafeResourceLocation::Unavailable { .. } => None,
    })
}

pub(super) struct ToolRowEnv<'a> {
    pub tool_state: Option<ToolState>,
    pub shimmer_phase: f32,
    pub state: &'a Entity<WorkbenchState>,
    pub palette: &'a SagePalette,
}

fn render_file_tool_row(
    id: String,
    icon: AssetIcon,
    icon_color: Hsla,
    display: &str,
    first_res: Option<ResourceRef>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let live = is_tool_live(env.tool_state);
    let hover = env.palette.row_hover;
    let (peek_st, peek_res) = (env.state.clone(), first_res.clone());
    let base_color = if live {
        env.palette.text_muted
    } else {
        env.palette.text_body
    };
    h_flex()
        .id(SharedString::from(id))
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
        .into_any_element()
}

pub(super) fn render_read_row(
    id: String,
    label: &str,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let first_res = first_resource(resources);
    let path_str = first_res
        .as_ref()
        .map(|r| r.relative_path.as_str())
        .unwrap_or(label);
    let live = is_tool_live(env.tool_state);
    let display = if live {
        format!("Reading {path_str}")
    } else {
        format!("Read {path_str}")
    };
    let icon_color = if live {
        env.palette.accent
    } else {
        env.palette.text_muted
    };
    render_file_tool_row(id, AssetIcon::Eye, icon_color, &display, first_res, env)
}

pub(super) fn render_edit_row(
    id: String,
    verbs: (&'static str, &'static str),
    label: &str,
    resources: &[SafeResourceLocation],
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let (verb, live_verb) = verbs;
    let first_res = first_resource(resources);
    let path_str = first_res
        .as_ref()
        .map(|r| r.relative_path.as_str())
        .unwrap_or(label);
    let live = is_tool_live(env.tool_state);
    let display = if live {
        format!("{live_verb} {path_str}")
    } else {
        format!("{verb} {path_str}")
    };
    let icon_color = match env.tool_state {
        Some(ToolState::InProgress | ToolState::Pending) => env.palette.accent,
        Some(ToolState::Completed) => env.palette.success,
        Some(ToolState::Failed) => env.palette.danger,
        _ => env.palette.text_muted,
    };
    render_file_tool_row(
        id,
        AssetIcon::FileDiff,
        icon_color,
        &display,
        first_res,
        env,
    )
}

pub(super) fn render_search_row(
    id: String,
    label: &str,
    query: &str,
    resources: &[SafeResourceLocation],
    match_count: Option<u32>,
    env: &ToolRowEnv<'_>,
) -> AnyElement {
    let first_res = first_resource(resources);
    let palette = env.palette;
    let hover = palette.row_hover;
    let (peek_st, peek_res) = (env.state.clone(), first_res.clone());
    let raw = if !query.trim().is_empty() {
        query
    } else {
        label
    };
    let live = is_tool_live(env.tool_state);
    let text = if live {
        format!("Searching {raw}")
    } else {
        raw.to_owned()
    };
    let base_color = if live {
        palette.text_muted
    } else {
        palette.text_body
    };

    h_flex()
        .id(SharedString::from(id))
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
                .text_color(if live {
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
        })
        .into_any_element()
}

pub(super) fn render_mcp_row(
    server: &str,
    tool: &str,
    args: Option<&str>,
    result: Option<&str>,
    state: Option<ToolState>,
    shimmer_phase: f32,
    palette: &SagePalette,
) -> AnyElement {
    let name = if server.trim().is_empty() {
        tool.to_owned()
    } else {
        format!("{server}/{tool}")
    };
    let live = is_tool_live(state);
    let tail = result.filter(|s| !s.trim().is_empty()).or(match state {
        Some(ToolState::Completed) => Some("ok"),
        Some(ToolState::Failed) => Some("failed"),
        Some(ToolState::InProgress | ToolState::Pending) => Some("running"),
        _ => None,
    });
    h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(AssetIcon::Wrench)
                .size(px(12.0))
                .text_color(if live {
                    palette.accent
                } else {
                    palette.text_muted
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if live {
                    palette.text_muted
                } else {
                    palette.text_primary
                })
                .child(render_shimmer_text(
                    &name,
                    live,
                    shimmer_phase,
                    if live {
                        palette.text_muted
                    } else {
                        palette.text_primary
                    },
                    shimmer_glow(palette),
                )),
        )
        .when_some(args.filter(|s| !s.trim().is_empty()), |r, a| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .child(render_shimmer_text(
                        a,
                        live,
                        shimmer_phase,
                        palette.text_muted,
                        shimmer_glow(palette),
                    )),
            )
        })
        .when(args.is_none_or(|s| s.trim().is_empty()), |r| {
            r.child(div().flex_1())
        })
        .when_some(tail, |r, t| {
            r.child(
                div()
                    .max_w(px(140.0))
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(if state == Some(ToolState::Completed) {
                        palette.success
                    } else if live {
                        palette.accent
                    } else {
                        palette.text_dim
                    })
                    .child(t.to_owned()),
            )
        })
        .into_any_element()
}

pub(super) fn render_web_row(
    label: &str,
    summary: Option<&str>,
    state: Option<ToolState>,
    shimmer_phase: f32,
    palette: &SagePalette,
) -> AnyElement {
    let live = is_tool_live(state);
    let base_color = if live {
        palette.text_muted
    } else {
        palette.text_body
    };
    h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(AssetIcon::Globe)
                .size(px(12.0))
                .text_color(if live {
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
                .text_size(px(11.5))
                .text_color(base_color)
                .child(render_shimmer_text(
                    label,
                    live,
                    shimmer_phase,
                    base_color,
                    shimmer_glow(palette),
                )),
        )
        .when_some(summary.filter(|s| !s.trim().is_empty()), |r, s| {
            r.child(
                div()
                    .max_w(px(150.0))
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(s.to_owned()),
            )
        })
        .when(live, |r| {
            r.child(
                div()
                    .text_size(px(10.5))
                    .text_color(palette.accent)
                    .child("running"),
            )
        })
        .into_any_element()
}

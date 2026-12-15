//! Extra tool renderers (multi-resource chips, failure/output summary blocks, `Think`,
//! `SwitchMode`), subagent child-thread correlation, and `CompactionNotice`/`Unsupported` pills.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::contract::SageActivityId;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::resource::ResourceRef;

use super::display_prefs::is_tool_live;
use super::shimmer::render_shimmer_text;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_EXTRA_RESOURCE_CHIPS: usize = 8;
const MAX_OUTPUT_SUMMARY_CHARS: usize = 600;

/// Correlates a `ToolPresentation::Subagent` item with a sibling `ItemContent::Collaboration`
/// in the same turn so clicking the row opens its real persisted child transcript.
/// Returns `(collaboration_item_id, child_thread_id)`.
pub(crate) fn resolve_subagent_child_binding<'a>(
    turn_items: &'a [ItemProjection],
    sub_item: &'a ItemProjection,
    activity_id: Option<&SageActivityId>,
    label: &str,
) -> Option<(&'a str, &'a str)> {
    let target_act = activity_id.or(sub_item.activity_id.as_ref());
    if let Some(target) = target_act {
        for item in turn_items {
            if let ItemContent::Collaboration {
                activity_id: col_act,
                agent_key,
                agent_keys,
                ..
            } = &item.content
                && col_act.as_ref().or(item.activity_id.as_ref()) == Some(target)
                && let Some(child) = agent_key
                    .as_ref()
                    .map(|k| k.as_str())
                    .or_else(|| agent_keys.as_slice().first().map(|k| k.as_str()))
            {
                return Some((item.id.as_str(), child));
            }
        }
    }
    let needle = label.trim();
    if !needle.is_empty() {
        for item in turn_items {
            if let ItemContent::Collaboration {
                label: col_label,
                receiver_labels,
                agent_key,
                agent_keys,
                ..
            } = &item.content
            {
                let role = receiver_labels
                    .as_slice()
                    .first()
                    .map(|r| r.as_str())
                    .unwrap_or_else(|| col_label.as_str())
                    .trim();
                if role.eq_ignore_ascii_case(needle)
                    && let Some(child) = agent_key
                        .as_ref()
                        .map(|k| k.as_str())
                        .or_else(|| agent_keys.as_slice().first().map(|k| k.as_str()))
                {
                    return Some((item.id.as_str(), child));
                }
            }
        }
    }
    None
}

/// Extracts all valid workspace resources from a tool presentation's resource list.
pub(super) fn extract_resources(resources: &[SafeResourceLocation]) -> Vec<ResourceRef> {
    let mut out = Vec::new();
    for loc in resources {
        if let SafeResourceLocation::Resource { resource } = loc {
            let root_id = resource.root_id.as_str().to_owned();
            let relative_path = resource.relative_path.as_str().to_owned();
            if !out
                .iter()
                .any(|r: &ResourceRef| r.root_id == root_id && r.relative_path == relative_path)
            {
                out.push(ResourceRef {
                    root_id,
                    relative_path,
                });
            }
        }
    }
    out
}

/// Renders compact clickable file chips for additional resources beyond the primary file.
pub(super) fn render_extra_resources(
    id_prefix: &str,
    extras: &[ResourceRef],
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let mut row = h_flex()
        .pl(px(22.0))
        .gap(px(4.0))
        .flex_wrap()
        .items_center();
    for (idx, res) in extras.iter().take(MAX_EXTRA_RESOURCE_CHIPS).enumerate() {
        let editor_st = state.clone();
        let editor_res = res.clone();
        let short_name = res
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(res.relative_path.as_str())
            .to_owned();
        row = row.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-x{idx}")))
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(5.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(10.5))
                .text_color(palette.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let target = editor_res.clone();
                    editor_st.update(cx, |s, cx| s.open_file_in_editor(target, cx));
                })
                .child(short_name),
        );
    }
    if extras.len() > MAX_EXTRA_RESOURCE_CHIPS {
        let rem = extras.len() - MAX_EXTRA_RESOURCE_CHIPS;
        row = row.child(
            div()
                .px(px(5.0))
                .py(px(1.5))
                .text_size(px(10.5))
                .text_color(palette.text_dim)
                .child(format!("+{rem} more")),
        );
    }
    row.into_any_element()
}

/// Renders a bounded output or error summary block under a tool row.
pub(super) fn render_tool_output_summary(
    summary: &str,
    failed: bool,
    palette: &SagePalette,
) -> AnyElement {
    let trimmed = summary.trim();
    let clipped: String = if trimmed.chars().count() > MAX_OUTPUT_SUMMARY_CHARS {
        let mut s: String = trimmed.chars().take(MAX_OUTPUT_SUMMARY_CHARS).collect();
        s.push('…');
        s
    } else {
        trimmed.to_owned()
    };
    div()
        .ml(px(18.0))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(palette.window)
        .border_1()
        .border_color(if failed {
            palette.danger.opacity(0.45)
        } else {
            palette.hairline
        })
        .font_family(MONO_FONT_FAMILY)
        .text_size(px(11.0))
        .line_height(px(16.0))
        .whitespace_normal()
        .text_color(if failed {
            palette.danger
        } else {
            palette.text_muted
        })
        .child(clipped)
        .into_any_element()
}

pub(super) fn render_think_row(
    label: &str,
    summary: Option<&str>,
    tool_state: Option<ToolState>,
    shimmer_phase: f32,
    palette: &SagePalette,
) -> AnyElement {
    let live = is_tool_live(tool_state);
    let heading = if label.trim().is_empty() {
        if live { "Thinking…" } else { "Thought" }
    } else {
        label
    };
    let glow = if palette.is_dark {
        hsla(0.0, 0.0, 0.98, 1.0)
    } else {
        palette.accent
    };
    let base = palette.text_muted;
    v_flex()
        .gap(px(3.0))
        .child(
            h_flex()
                .min_h(px(24.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::Brain)
                        .size(px(12.5))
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
                        .text_size(px(12.0))
                        .text_color(base)
                        .child(render_shimmer_text(
                            heading,
                            live,
                            shimmer_phase,
                            base,
                            glow,
                        )),
                ),
        )
        .when_some(summary.filter(|s| !s.trim().is_empty()), |col, sum| {
            col.child(render_tool_output_summary(
                sum,
                tool_state == Some(ToolState::Failed),
                palette,
            ))
        })
        .into_any_element()
}

pub(super) fn render_switch_mode_row(
    label: &str,
    mode_label: Option<&str>,
    mode_id: Option<&str>,
    detail: Option<&str>,
    tool_state: Option<ToolState>,
    palette: &SagePalette,
) -> AnyElement {
    let mode = mode_label
        .or(mode_id)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let base = match mode {
        Some(m) => format!("Switched mode to {m}"),
        None if !label.trim().is_empty() => label.to_owned(),
        None => "Switched mode".to_owned(),
    };
    let text = match detail
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != base)
    {
        Some(extra) => format!("{base}: {}", extra.lines().next().unwrap_or(extra).trim()),
        None => base,
    };
    let tone = match tool_state {
        Some(ToolState::Failed) => palette.danger,
        Some(ToolState::InProgress | ToolState::Pending) => palette.accent,
        _ => palette.text_muted,
    };
    h_flex()
        .min_h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .child(
            Icon::new(IconName::Settings)
                .size(px(12.0))
                .text_color(tone),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .child(text),
        )
        .into_any_element()
}

pub(super) fn render_compaction_notice(palette: &SagePalette) -> AnyElement {
    h_flex()
        .w_full()
        .py(px(4.0))
        .gap(px(10.0))
        .items_center()
        .child(div().flex_1().h(px(1.0)).bg(palette.hairline))
        .child(
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child("Context compacted"),
        )
        .child(div().flex_1().h(px(1.0)).bg(palette.hairline))
        .into_any_element()
}

pub(super) fn render_unsupported_pill(
    category: &str,
    summary: &str,
    palette: &SagePalette,
) -> AnyElement {
    let cat = category.trim();
    let sum = summary.trim();
    let label = match (cat.is_empty(), sum.is_empty()) {
        (false, false) => format!("Unsupported ({cat}): {sum}"),
        (false, true) => format!("Unsupported item ({cat})"),
        (true, false) => format!("Unsupported: {sum}"),
        (true, true) => "Unsupported item".to_owned(),
    };
    let clipped: String = label.chars().take(180).collect();
    h_flex()
        .w_full()
        .px(px(10.0))
        .py(px(5.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(
            Icon::new(IconName::Info)
                .size(px(12.0))
                .text_color(palette.text_dim),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(clipped),
        )
        .into_any_element()
}

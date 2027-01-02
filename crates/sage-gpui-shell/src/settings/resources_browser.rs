//! Expandable single `"Browser Preview"` row for `Settings -> Resources` (`#1449`).

use std::cmp::Reverse;

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, px,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_resource_monitor::{BrowserProcessRole, ProcessCategory, ResourceProcessSample};

use super::super::rows::{count_badge, muted_text, row_title};
use super::super::ui::{card_row, format_mb, utilization_bar};
use super::{format_cpu_percent, format_process_count};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, fold_icon};

fn child_role(proc_item: &ResourceProcessSample) -> BrowserProcessRole {
    proc_item.browser_role.unwrap_or(match proc_item.category {
        ProcessCategory::WebviewMain => BrowserProcessRole::Browser,
        ProcessCategory::WebviewRenderer => BrowserProcessRole::PageRenderer,
        ProcessCategory::WebviewGpu => BrowserProcessRole::Gpu,
        _ => BrowserProcessRole::Utility,
    })
}

#[derive(IntoElement)]
pub(super) struct BrowserPreviewRow {
    pub(super) children: Vec<ResourceProcessSample>,
    pub(super) memory_bytes: u64,
    pub(super) cpu_percent: f64,
    pub(super) ratio: f32,
    pub(super) palette: SagePalette,
    pub(super) mono: SharedString,
}

impl RenderOnce for BrowserPreviewRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let expanded_state =
            window.use_keyed_state("settings-resources-browser-expanded", cx, |_, _| false);
        let expanded = *expanded_state.read(cx);
        let palette = self.palette;
        let proc_count = self.children.len();
        self.children.sort_by_key(|p| {
            let role = child_role(p);
            (role.sort_rank(), Reverse(p.unique_memory_bytes), p.pid)
        });

        let header = h_flex()
            .id("resources-browser-preview-toggle")
            .debug_selector(|| "resources-browser-preview-row".to_owned())
            .w_full()
            .min_w_0()
            .justify_between()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .rounded(px(6.0))
            .hover(move |s| s.bg(palette.row_hover))
            .button_stop("Browser Preview", &palette)
            .on_click(move |_, _, cx| {
                expanded_state.update(cx, |open, cx| {
                    *open = !*open;
                    cx.notify();
                });
            })
            .child(
                h_flex()
                    .flex_1()
                    .gap(px(8.0))
                    .min_w_0()
                    .items_center()
                    .child(
                        fold_icon(expanded)
                            .size(px(13.0))
                            .flex_shrink_0()
                            .text_color(palette.text_muted),
                    )
                    .child(
                        row_title("Browser Preview", palette)
                            .text_size(ui_px(12.5))
                            .truncate(),
                    )
                    .child(muted_text(px(11.5), "1 shared Chromium", palette).truncate())
                    .child(count_badge(format_process_count(proc_count), palette)),
            )
            .child(
                muted_text(
                    px(12.0),
                    format!(
                        "{} · {}",
                        format_mb(self.memory_bytes),
                        format_cpu_percent(self.cpu_percent)
                    ),
                    palette,
                )
                .text_color(palette.text_secondary)
                .font_family(self.mono.clone())
                .flex_shrink_0(),
            );

        let children = self.children;
        let mono = self.mono;
        let children_panel = expanded.then(move || {
            let rows = children.into_iter().map(|child| {
                let role = child_role(&child);
                let role_label = role.label();
                let pid = child.pid;
                let usage = format!(
                    "{} · {}",
                    format_mb(child.unique_memory_bytes),
                    format_cpu_percent(child.cpu_percent)
                );
                h_flex()
                    .debug_selector(move || format!("resources-browser-child-{pid}:{role_label}"))
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .py(px(3.0))
                    .child(
                        h_flex()
                            .flex_1()
                            .gap(px(8.0))
                            .min_w_0()
                            .items_center()
                            .child(
                                muted_text(px(12.0), role_label, palette)
                                    .font_medium()
                                    .text_color(palette.text_primary)
                                    .truncate(),
                            )
                            .child(
                                muted_text(px(11.0), format!("PID {pid}"), palette)
                                    .font_family(mono.clone())
                                    .flex_shrink_0(),
                            ),
                    )
                    .child(
                        muted_text(px(11.5), usage, palette)
                            .text_color(palette.text_secondary)
                            .font_family(mono.clone())
                            .flex_shrink_0(),
                    )
            });
            v_flex()
                .debug_selector(|| "resources-browser-children".to_owned())
                .w_full()
                .min_w_0()
                .pl(px(20.0))
                .pt(px(6.0))
                .mt(px(4.0))
                .gap(px(2.0))
                .border_t_1()
                .border_color(palette.hairline)
                .children(rows)
        });

        card_row()
            .gap(px(6.0))
            .child(header)
            .child(utilization_bar(
                self.ratio,
                palette.brand_antigravity,
                palette,
            ))
            .children(children_panel)
    }
}

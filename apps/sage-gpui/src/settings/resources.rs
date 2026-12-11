//! Live async process-tree telemetry and workbench runtime counters (`Resources`).

use gpui::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_resource_monitor::{
    ProcessCategory, ResourceAggregate, ResourceProcessSample, ResourceSnapshot,
};

use super::SettingsView;
use super::ui::{action_button, format_mb, metric_tile, section_header, subcard, utilization_bar};
use crate::theme::SagePalette;

const MAX_DISPLAY_PROCESSES: usize = 12;

pub(super) fn render_resources(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let (open_tabs, cached_chats) = {
        let s = view.state.read(cx);
        (s.editor_tabs.len(), s.chat_pages.len())
    };
    let header = h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(section_header(
            "Resources",
            "Live async process-tree memory, child harnesses, and workbench runtime counts.",
            palette,
        ))
        .child(action_button(
            "refresh-resources",
            if view.resources_loading {
                "Sampling..."
            } else {
                "Refresh"
            },
            IconName::RefreshCw,
            view.resources_loading,
            palette,
            cx.listener(|this, _, _, cx| this.refresh_resources(cx)),
        ));

    let runtime_counts = h_flex()
        .flex_wrap()
        .gap_3()
        .child(metric_tile(
            "Open Editor Tabs",
            open_tabs.to_string(),
            "active resources".to_owned(),
            palette,
            &mono,
        ))
        .child(metric_tile(
            "Cached Chats",
            cached_chats.to_string(),
            "loaded pages".to_owned(),
            palette,
            &mono,
        ))
        .child(metric_tile(
            "Active Terminals",
            view.active_terminals.to_string(),
            "live PTY sessions".to_owned(),
            palette,
            &mono,
        ));

    let Some(snapshot) = view.resource_snapshot.as_ref() else {
        return v_flex()
            .gap_4()
            .child(header)
            .child(runtime_counts)
            .child(
                subcard(palette).child(
                    div()
                        .text_sm()
                        .text_color(palette.text_muted)
                        .child("Collecting live process telemetry on background executor..."),
                ),
            )
            .into_any_element();
    };

    v_flex()
        .gap_4()
        .child(header)
        .child(runtime_counts)
        .child(render_summary(snapshot, palette, &mono))
        .child(render_categories(snapshot, palette, &mono))
        .child(render_top_processes(snapshot, palette, &mono))
        .into_any_element()
}

fn render_summary(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    h_flex()
        .flex_wrap()
        .gap_3()
        .child(metric_tile(
            "Sage RSS",
            format_mb(snapshot.all.current_rss_bytes),
            format!("Peak {}", format_mb(snapshot.all.peak_rss_bytes)),
            palette,
            mono,
        ))
        .child(metric_tile(
            "Child Harnesses",
            snapshot.harnesses.process_count.to_string(),
            format!("{} RSS", format_mb(snapshot.harnesses.current_rss_bytes)),
            palette,
            mono,
        ))
        .child(metric_tile(
            "Total CPU",
            format!("{:.1}%", snapshot.all.current_cpu_percent),
            format!(
                "{} procs · {:.1} ms",
                snapshot.all.process_count,
                snapshot.collection_duration_micros as f64 / 1000.0
            ),
            palette,
            mono,
        ))
        .into_any_element()
}

fn render_categories(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    let total_rss = snapshot.all.current_rss_bytes.max(1) as f32;
    let rows: [(&str, &ResourceAggregate, Hsla); 3] = [
        ("App & Agents", &snapshot.app_and_agents, palette.accent),
        ("Harnesses", &snapshot.harnesses, palette.brand_claude),
        (
            "WebView / Preview",
            &snapshot.webview,
            palette.brand_antigravity,
        ),
    ];

    subcard(palette)
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(palette.text_secondary)
                .child("Category Breakdown"),
        )
        .children(rows.into_iter().map(|(label, agg, bar_color)| {
            let ratio = (agg.current_rss_bytes as f32 / total_rss).clamp(0.0, 1.0);
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_primary)
                                .child(format!("{label} ({})", agg.process_count)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(palette.text_secondary)
                                .child(format!(
                                    "{} · {:.1}% CPU",
                                    format_mb(agg.current_rss_bytes),
                                    agg.current_cpu_percent
                                )),
                        ),
                )
                .child(utilization_bar(ratio, bar_color, palette))
        }))
        .into_any_element()
}

fn render_top_processes(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    let mut procs = snapshot.processes.clone();
    procs.sort_by_key(|p| std::cmp::Reverse(p.rss_bytes));
    procs.truncate(MAX_DISPLAY_PROCESSES);
    let max_rss = procs.first().map_or(1, |p| p.rss_bytes.max(1)) as f32;

    subcard(palette)
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(palette.text_secondary)
                .child(format!("Top Processes (showing {})", procs.len())),
        )
        .when(procs.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("No active processes reported."),
            )
        })
        .children(procs.into_iter().map(|proc_item| {
            let ratio = (proc_item.rss_bytes as f32 / max_rss).clamp(0.0, 1.0);
            render_process_row(proc_item, ratio, palette, mono)
        }))
        .into_any_element()
}

fn render_process_row(
    proc_item: ResourceProcessSample,
    ratio: f32,
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    v_flex()
        .gap_1()
        .py_1()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(proc_item.name),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(palette.text_muted)
                                .child(format!("PID {}", proc_item.pid)),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_sm()
                                .bg(palette.row_selected)
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .child(category_label(proc_item.category)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(palette.text_secondary)
                        .flex_shrink_0()
                        .child(format!(
                            "{} · {:.1}%",
                            format_mb(proc_item.rss_bytes),
                            proc_item.cpu_percent
                        )),
                ),
        )
        .child(utilization_bar(ratio, palette.accent, palette))
        .into_any_element()
}

fn category_label(cat: ProcessCategory) -> &'static str {
    match cat {
        ProcessCategory::App => "app",
        ProcessCategory::Harness => "harness",
        ProcessCategory::Terminal => "terminal",
        ProcessCategory::AppChild => "child",
        ProcessCategory::WebviewMain => "webview",
        ProcessCategory::WebviewRenderer => "renderer",
        ProcessCategory::WebviewGpu => "gpu",
        ProcessCategory::WebviewUtility => "utility",
    }
}

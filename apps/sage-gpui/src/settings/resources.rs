//! Live async process-tree telemetry and workbench runtime counters (`Resources`),
//! paired with a visibility-gated 3-second auto-poll indicator.

use gpui::{Context, Div, Hsla, ParentElement, SharedString, Styled, div, px};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_resource_monitor::{
    ProcessCategory, ResourceAggregate, ResourceProcessSample, ResourceSnapshot,
};

use super::SettingsView;
use super::probes::RESOURCES_AUTO_POLL_INTERVAL_SECS;
use super::rows::{muted_text, note_row, rows_card};
use super::ui::{
    card_row, card_section, card_surface, format_mb, icon_action_button, linear_card, metric_tile,
    page_header_with_actions, utilization_bar,
};
use crate::loading::{SpinnerSize, render_spinner};
use crate::theme::SagePalette;

const MAX_DISPLAY_PROCESSES: usize = 12;

/// Formats a CPU usage percentage, clamping negative zero / sub-0.05 noise to `0.0%`.
pub fn format_cpu_percent(raw: f64) -> String {
    let cpu = if !raw.is_finite() || raw < 0.0 || raw.abs() < 0.05 {
        0.0
    } else {
        raw
    };
    format!("{cpu:.1}%")
}

/// Formats a process count with proper singular/plural grammar (`1 proc` vs `N procs`).
pub fn format_process_count(count: usize) -> String {
    if count == 1 {
        "1 proc".to_owned()
    } else {
        format!("{count} procs")
    }
}

pub(super) fn render_resources(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let mono = cx.theme().mono_font_family.clone();
    let (open_tabs, cached_chats) = {
        let s = view.state.read(cx);
        (s.editor_tabs.len(), s.chat_pages.len())
    };

    let live_pill = h_flex()
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded_full()
        .bg(card_surface(palette))
        .border_1()
        .border_color(palette.hairline)
        .child(
            div()
                .size(px(6.0))
                .rounded_full()
                .bg(if view.is_resources_auto_poll_active() {
                    palette.success
                } else {
                    palette.text_muted
                }),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_medium()
                .text_color(palette.text_secondary)
                .child(format!("Live · {RESOURCES_AUTO_POLL_INTERVAL_SECS}s")),
        );

    let header = page_header_with_actions(
        "Resources",
        "Live process-tree memory, child harnesses, and workbench runtime counters.",
        palette,
        h_flex()
            .items_center()
            .gap(px(8.0))
            .child(live_pill)
            .child(icon_action_button(
                "refresh-resources",
                IconName::RefreshCw,
                if view.resources_loading {
                    "Measuring usage…"
                } else {
                    "Refresh resource usage"
                },
                view.resources_loading,
                palette,
                cx.listener(|this, _, _, cx| this.refresh_resources(cx)),
            )),
    );

    let runtime_counts = h_flex()
        .flex_wrap()
        .gap(px(10.0))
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
            "active terminals".to_owned(),
            palette,
            &mono,
        ));

    let page = v_flex().gap(px(24.0)).child(header).child(card_section(
        "Workbench Runtime",
        Some("Active tabs, hydrated chat pages, and integrated terminals."),
        runtime_counts,
        palette,
    ));
    let Some(snapshot) = view.resource_snapshot.as_ref() else {
        let measuring = h_flex()
            .items_center()
            .gap(px(7.0))
            .child(render_spinner(
                "resources-measuring-spinner",
                SpinnerSize::Sm,
                palette.text_muted,
                true,
            ))
            .child(muted_text(px(12.5), "Measuring usage…", palette));
        return page.child(linear_card(palette).child(card_row().child(measuring)));
    };

    page.child(card_section(
        "Memory & CPU",
        Some("Sampled asynchronously off the UI thread while this page is open."),
        render_summary(snapshot, palette, &mono),
        palette,
    ))
    .child(render_categories(snapshot, palette, &mono))
    .child(render_top_processes(snapshot, palette, &mono))
}

fn render_summary(snapshot: &ResourceSnapshot, palette: SagePalette, mono: &SharedString) -> Div {
    h_flex()
        .flex_wrap()
        .gap(px(10.0))
        .child(metric_tile(
            "Total Process Tree",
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
            format_cpu_percent(snapshot.all.current_cpu_percent),
            format!(
                "{} · {:.1} ms",
                format_process_count(snapshot.all.process_count),
                snapshot.collection_duration_micros as f64 / 1000.0
            ),
            palette,
            mono,
        ))
}

fn render_categories(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let total_rss = snapshot.all.current_rss_bytes.max(1) as f32;
    // W56-P3-12: `app_and_agents` includes harness processes in the shared aggregator; subtract
    // harnesses so the three breakdown rows partition `Total Process Tree` without double-counting.
    let app_only = ResourceAggregate {
        process_count: snapshot
            .app_and_agents
            .process_count
            .saturating_sub(snapshot.harnesses.process_count),
        current_cpu_percent: (snapshot.app_and_agents.current_cpu_percent
            - snapshot.harnesses.current_cpu_percent)
            .max(0.0),
        current_rss_bytes: snapshot
            .app_and_agents
            .current_rss_bytes
            .saturating_sub(snapshot.harnesses.current_rss_bytes),
        ..snapshot.app_and_agents.clone()
    };
    let rows: [(&str, &ResourceAggregate, Hsla); 3] = [
        ("Sage App & Terminals", &app_only, palette.accent),
        ("Harnesses", &snapshot.harnesses, palette.brand_claude),
        (
            "Browser Preview",
            &snapshot.webview,
            palette.brand_antigravity,
        ),
    ];

    let rows = rows.map(|(label, agg, bar_color)| {
        let ratio = (agg.current_rss_bytes as f32 / total_rss).clamp(0.0, 1.0);
        card_row()
            .gap(px(7.0))
            .child(usage_line(
                div()
                    .text_size(px(12.5))
                    .font_medium()
                    .text_color(palette.text_primary)
                    .child(format!("{label} ({})", agg.process_count)),
                format!(
                    "{} · {} CPU",
                    format_mb(agg.current_rss_bytes),
                    format_cpu_percent(agg.current_cpu_percent)
                ),
                palette,
                mono,
            ))
            .child(utilization_bar(ratio, bar_color, palette))
    });

    card_section(
        "Category Breakdown",
        Some("Memory share across the Sage app, child agents, and Browser Preview."),
        rows_card(rows, palette),
        palette,
    )
}

fn render_top_processes(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let mut procs = snapshot.processes.clone();
    procs.sort_by_key(|p| std::cmp::Reverse(p.rss_bytes));
    procs.truncate(MAX_DISPLAY_PROCESSES);
    let max_rss = procs.first().map_or(1, |p| p.rss_bytes.max(1)) as f32;
    let count = procs.len();

    let mut rows: Vec<Div> = procs
        .into_iter()
        .map(|process| {
            let ratio = (process.rss_bytes as f32 / max_rss).clamp(0.0, 1.0);
            render_process_row(process, ratio, palette, mono)
        })
        .collect();
    if rows.is_empty() {
        rows.push(note_row("No active processes reported.", palette));
    }

    card_section(
        format!("Top Processes ({count})"),
        Some("Highest resident memory consumers in Sage's process tree."),
        rows_card(rows, palette),
        palette,
    )
}

fn render_process_row(
    proc_item: ResourceProcessSample,
    ratio: f32,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    card_row()
        .gap(px(6.0))
        .child(usage_line(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(proc_item.name),
                )
                .child(
                    muted_text(px(11.5), format!("PID {}", proc_item.pid), palette)
                        .font_family(mono.clone()),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(palette.row_selected)
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .child(category_label(proc_item.category)),
                ),
            format!(
                "{} · {}",
                format_mb(proc_item.rss_bytes),
                format_cpu_percent(proc_item.cpu_percent)
            ),
            palette,
            mono,
        ))
        .child(utilization_bar(ratio, palette.accent, palette))
}

fn usage_line(name: Div, usage: String, palette: SagePalette, mono: &SharedString) -> Div {
    h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(name)
        .child(
            div()
                .text_size(px(12.0))
                .font_family(mono.clone())
                .text_color(palette.text_secondary)
                .flex_shrink_0()
                .child(usage),
        )
}

fn category_label(cat: ProcessCategory) -> &'static str {
    match cat {
        ProcessCategory::App => "app",
        ProcessCategory::Harness => "harness",
        ProcessCategory::Terminal => "terminal",
        ProcessCategory::AppChild => "child",
        ProcessCategory::WebviewMain => "browser",
        ProcessCategory::WebviewRenderer => "renderer",
        ProcessCategory::WebviewGpu => "gpu",
        ProcessCategory::WebviewUtility => "utility",
    }
}

//! Live async process-tree telemetry and workbench runtime counters (`Resources`),
//! paired with a visibility-gated 3-second auto-poll indicator.

#[path = "resources_browser.rs"]
mod browser;

use std::cmp::Reverse;

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Styled, div, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_resource_monitor::{
    ProcessCategory, ResourceAggregate, ResourceProcessSample, ResourceSnapshot,
};

use self::browser::BrowserPreviewRow;
use super::SettingsView;
use super::probes::RESOURCES_AUTO_POLL_INTERVAL_SECS;
use super::rows::{count_badge, muted_text, note_row, row_title, rows_card, rows_section};
use super::ui::{
    card_row, card_section, card_surface, format_mb, icon_action_button, linear_card, metric_tiles,
    page_header_with_actions, subsection_header, utilization_bar,
};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::theme::{SagePalette, ui_px};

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

impl SettingsView {
    /// Seeds a deterministic `ResourceSnapshot` in GPUI tests without spawning OS polling.
    pub fn set_resource_snapshot_for_test(
        &mut self,
        snapshot: ResourceSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.stop_resources_auto_poll();
        self.resource_snapshot = Some(snapshot);
        cx.notify();
    }
}

fn dynamic_card_section(
    title: impl IntoElement,
    subtitle: impl Into<SharedString>,
    card: impl IntoElement,
    palette: SagePalette,
) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header(title, Some(subtitle.into()), palette))
        .child(card)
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

    let live = format!("Live · {RESOURCES_AUTO_POLL_INTERVAL_SECS}s");
    let live_pill = h_flex()
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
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
            muted_text(px(11.5), live, palette)
                .font_medium()
                .text_color(palette.text_secondary),
        );

    let header = page_header_with_actions(
        "Resources",
        "Live process-tree memory, child harnesses, and workbench runtime counters.",
        palette,
        h_flex()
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

    let runtime_counts = [
        ("Open Editor Tabs", open_tabs, "active resources"),
        ("Cached Chats", cached_chats, "loaded pages"),
        (
            "Active Terminals",
            view.active_terminals,
            "active terminals",
        ),
    ];
    let runtime_counts =
        runtime_counts.map(|(label, count, unit)| (label, count.to_string(), unit.to_owned()));

    let page = v_flex().gap(px(24.0)).child(header).child(card_section(
        "Workbench Runtime",
        Some("Active tabs, hydrated chat pages, and integrated terminals."),
        metric_tiles(runtime_counts, palette, &mono),
        palette,
    ));
    let Some(snapshot) = view.resource_snapshot.as_ref() else {
        let id = "resources-measuring-spinner";
        let measuring = loading_line(id, "Measuring usage…", &palette);
        return page.child(linear_card(palette).child(card_row().child(measuring)));
    };

    let accounting_label = snapshot.memory_accounting.label();
    let memory_subtitle =
        format!("Sampled asynchronously · {accounting_label} (shared pages not double-counted).");
    page.child(
        dynamic_card_section(
            "Memory & CPU",
            memory_subtitle,
            render_summary(snapshot, palette, &mono),
            palette,
        )
        .debug_selector(move || format!("resources-memory-accounting:{accounting_label}")),
    )
    .child(render_categories(snapshot, palette, &mono))
    .child(render_top_processes(snapshot, palette, &mono))
}

fn render_summary(snapshot: &ResourceSnapshot, palette: SagePalette, mono: &SharedString) -> Div {
    let (all, harnesses) = (&snapshot.all, &snapshot.harnesses);
    let processes = format_process_count(all.process_count);
    let sampled_ms = snapshot.collection_duration_micros as f64 / 1000.0;
    let short_label = snapshot.memory_accounting.short_label();
    let tiles = [
        (
            "Total Process Tree",
            format_mb(all.current_memory_bytes),
            format!("Peak {} · {short_label}", format_mb(all.peak_memory_bytes)),
        ),
        (
            "Child Harnesses",
            harnesses.process_count.to_string(),
            format!(
                "{} {short_label}",
                format_mb(harnesses.current_memory_bytes)
            ),
        ),
        (
            "Total CPU",
            format_cpu_percent(all.current_cpu_percent),
            format!("{processes} · {sampled_ms:.1} ms"),
        ),
    ];
    metric_tiles(tiles, palette, mono)
}

fn render_categories(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let total_memory = snapshot.all.current_memory_bytes.max(1) as f32;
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
        current_memory_bytes: snapshot
            .app_and_agents
            .current_memory_bytes
            .saturating_sub(snapshot.harnesses.current_memory_bytes),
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
        let ratio = (agg.current_memory_bytes as f32 / total_memory).clamp(0.0, 1.0);
        card_row()
            .gap(px(7.0))
            .child(usage_line(
                row_title(format!("{label} ({})", agg.process_count), palette)
                    .text_size(ui_px(12.5)),
                format!(
                    "{} · {} CPU",
                    format_mb(agg.current_memory_bytes),
                    format_cpu_percent(agg.current_cpu_percent)
                ),
                palette,
                mono,
            ))
            .child(utilization_bar(ratio, bar_color, palette))
    });

    rows_section(
        "Category Breakdown",
        "Memory share across the Sage app, child agents, and Browser Preview.",
        rows,
        palette,
    )
}

enum TopEntry {
    Process(ResourceProcessSample),
    BrowserGroup {
        children: Vec<ResourceProcessSample>,
        memory_bytes: u64,
        cpu_percent: f64,
    },
}

impl TopEntry {
    fn memory_bytes(&self) -> u64 {
        match self {
            Self::Process(proc_item) => proc_item.unique_memory_bytes,
            Self::BrowserGroup { memory_bytes, .. } => *memory_bytes,
        }
    }
}

fn render_top_processes(
    snapshot: &ResourceSnapshot,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let (browser_procs, other_procs): (Vec<_>, Vec<_>) = snapshot
        .processes
        .iter()
        .cloned()
        .partition(|p| p.category.is_browser());

    let mut entries: Vec<TopEntry> = other_procs.into_iter().map(TopEntry::Process).collect();
    if !browser_procs.is_empty() {
        let memory_bytes = if snapshot.webview.current_memory_bytes > 0 {
            snapshot.webview.current_memory_bytes
        } else {
            browser_procs
                .iter()
                .map(|p| p.unique_memory_bytes)
                .fold(0u64, u64::saturating_add)
        };
        let cpu_percent = if snapshot.webview.process_count > 0 {
            snapshot.webview.current_cpu_percent
        } else {
            browser_procs.iter().map(|p| p.cpu_percent).sum()
        };
        entries.push(TopEntry::BrowserGroup {
            children: browser_procs,
            memory_bytes,
            cpu_percent,
        });
    }

    entries.sort_by_key(|entry| Reverse(entry.memory_bytes()));
    entries.truncate(MAX_DISPLAY_PROCESSES);
    let max_memory = entries.first().map_or(1, |e| e.memory_bytes().max(1)) as f32;
    let count = entries.len();

    let mut rows: Vec<AnyElement> = entries
        .into_iter()
        .map(|entry| {
            let ratio = (entry.memory_bytes() as f32 / max_memory).clamp(0.0, 1.0);
            match entry {
                TopEntry::Process(process) => {
                    render_process_row(process, ratio, palette, mono).into_any_element()
                }
                TopEntry::BrowserGroup {
                    children,
                    memory_bytes,
                    cpu_percent,
                } => BrowserPreviewRow {
                    children,
                    memory_bytes,
                    cpu_percent,
                    ratio,
                    palette,
                    mono: mono.clone(),
                }
                .into_any_element(),
            }
        })
        .collect();
    if rows.is_empty() {
        rows.push(note_row("No active processes reported.", palette).into_any_element());
    }

    dynamic_card_section(
        format!("Top Processes ({count})"),
        format!(
            "Highest {} consumers in Sage's process tree.",
            snapshot.memory_accounting.label()
        ),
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
    let pid = proc_item.pid;
    card_row()
        .debug_selector(move || format!("resources-process-row-{pid}"))
        .gap(px(6.0))
        .child(usage_line(
            h_flex()
                .flex_1()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    row_title(proc_item.name, palette)
                        .text_size(ui_px(12.5))
                        .truncate(),
                )
                .child(
                    muted_text(px(11.5), format!("PID {pid}"), palette)
                        .font_family(mono.clone())
                        .flex_shrink_0(),
                )
                .child(count_badge(category_label(proc_item.category), palette)),
            format!(
                "{} · {}",
                format_mb(proc_item.unique_memory_bytes),
                format_cpu_percent(proc_item.cpu_percent)
            ),
            palette,
            mono,
        ))
        .child(utilization_bar(ratio, palette.accent, palette))
}

fn usage_line(name: Div, usage: String, palette: SagePalette, mono: &SharedString) -> Div {
    let usage = muted_text(px(12.0), usage, palette).text_color(palette.text_secondary);
    h_flex()
        .justify_between()
        .gap_2()
        .child(name)
        .child(usage.font_family(mono.clone()).flex_shrink_0())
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

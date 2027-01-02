//! Pure-Rust CSV and HiDPI PNG export for Tier 1 widget tables and native charts (0 MB Chromium).

use std::fmt::Write as _;

use gpui::{App, AppContext as _, Entity, Hsla, Window};
use sage_core::widget_spec::{BarMode, ChartKind, SharedPlotData};

pub use super::export_svg::{build_chart_svg, build_chart_svg_shared, supports_png_export};
use crate::mermaid::export::{export_raw_bytes, sanitize_filename_stem};
use crate::mermaid::rasterize_diagram_for_export;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

pub(crate) fn serialize_csv(columns: &[String], rows: &[&[String]]) -> Vec<u8> {
    let mut out = String::new();
    for cells in std::iter::once(columns).chain(rows.iter().copied()) {
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                let _ = write!(out, "\"{}\"", cell.replace('"', "\"\""));
            } else {
                out.push_str(cell);
            }
        }
        out.push('\n');
    }
    out.into_bytes()
}

pub(crate) fn export_table_csv(
    title: &str,
    columns: &[String],
    rows: &[&[String]],
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let name = format!("{}.csv", sanitize_filename_stem(title));
    export_raw_bytes(
        serialize_csv(columns, rows),
        &name,
        "CSV",
        state,
        window,
        cx,
    );
}

#[derive(Clone, Copy)]
pub(crate) struct ChartExportSpec<'a> {
    pub kind: ChartKind,
    pub bar_mode: BarMode,
    pub inner_radius: f32,
    pub title: &'a str,
    pub palette: SagePalette,
}

/// Builds the standalone SVG synchronously from borrowed `SharedPlotData` and moves only the
/// serialized SVG string into the async export task so no `ChartSeries` are retained (`#1392`).
pub(crate) fn export_chart_png_shared(
    spec: ChartExportSpec<'_>,
    plot: &SharedPlotData,
    colors: &[Hsla],
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let svg = build_chart_svg_shared(
        spec.kind,
        spec.bar_mode,
        spec.inner_radius,
        spec.title,
        plot,
        colors,
        spec.palette,
    );
    let name = format!("{}.png", sanitize_filename_stem(spec.title));
    let (scale, renderer, dark) = (
        window.scale_factor().max(2.0),
        cx.svg_renderer(),
        spec.palette.is_dark,
    );
    let owner = sage_gpui_core::native_dialog::extract_win32_hwnd(window);
    let folder = default_dir(&state, cx);
    cx.spawn(async move |cx| {
        let Some(path) = sage_gpui_core::native_dialog::prompt_save_path_with_filter(
            owner,
            folder,
            name,
            sage_gpui_core::native_dialog::PNG_SAVE_FILTER,
            cx,
        )
        .await
        else {
            return;
        };
        let written = cx.background_spawn(async move {
            let drawn = rasterize_diagram_for_export(&svg, true, dark, scale, &renderer)
                .map_err(|e| e.to_string())?;
            let sz = drawn.size(0);
            let px = drawn
                .as_bytes(0)
                .ok_or_else(|| "Rendered chart has no pixel buffer.".to_owned())?;
            let png =
                sage_workbench_store::encode_bgra_png(sz.width.0 as u32, sz.height.0 as u32, px)
                    .map_err(|e| e.to_string())?;
            std::fs::write(&path, png).map_err(|e| format!("Write failed: {e}"))?;
            Ok::<_, String>(path)
        });
        let (msg, failed) = match written.await {
            Ok(p) => (format!("Exported chart PNG to {}", p.display()), false),
            Err(e) => (format!("Could not export chart PNG: {e}"), true),
        };
        cx.update(|cx| toast(&state, msg, failed, cx));
    })
    .detach();
}

fn default_dir(state: &Entity<WorkbenchState>, cx: &App) -> std::path::PathBuf {
    let s = state.read(cx);
    s.active_project
        .as_ref()
        .and_then(|p| s.runtime.primary_workspace(&p.id).ok())
        .map(|w| w.root().to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

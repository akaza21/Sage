//! Pure-Rust CSV and HiDPI PNG export for Tier 1 widget tables and native charts (0 MB Chromium).

use std::fmt::Write as _;

use gpui::{App, AppContext as _, Entity, Hsla, Window};
use sage_core::widget_spec::{BarMode, ChartKind, ChartSeries};

use super::grouped_bar::widget_palette_color;
use super::line_area::{align_series_rows_ordered, contiguous_runs, line_area_domain};
use super::state::format_compact_number;
use crate::mermaid::export::{export_raw_bytes, sanitize_filename_stem};
use crate::mermaid::rasterize_diagram_for_export;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

pub fn supports_png_export(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::Bar | ChartKind::Line | ChartKind::Area | ChartKind::Pie
    )
}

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

#[expect(
    clippy::too_many_arguments,
    reason = "chart PNG export takes chart spec parameters, series data, palette, and GPUI handles"
)]
pub(crate) fn export_chart_png(
    kind: ChartKind,
    bar_mode: BarMode,
    inner_radius: f32,
    title: &str,
    series: Vec<(ChartSeries, Hsla)>,
    ordered_labels: Vec<String>,
    p: SagePalette,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let svg = build_chart_svg(
        kind,
        bar_mode,
        inner_radius,
        title,
        &series,
        &ordered_labels,
        p,
    );
    let name = format!("{}.png", sanitize_filename_stem(title));
    let (scale, renderer, dark) = (window.scale_factor().max(2.0), cx.svg_renderer(), p.is_dark);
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

fn hsla_hex(c: Hsla) -> String {
    let r = c.to_rgb();
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", ch(r.r), ch(r.g), ch(r.b))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Builds a standalone SVG snapshot for supported native charts (`Bar`, `Line`, `Area`, `Pie`).
pub fn build_chart_svg(
    kind: ChartKind,
    bar_mode: BarMode,
    inner_radius: f32,
    title: &str,
    series: &[(ChartSeries, Hsla)],
    ordered_labels: &[String],
    p: SagePalette,
) -> String {
    let (w, h) = (720.0_f32, 360.0_f32);
    let (bg, fg, muted, grid) = (
        hsla_hex(p.subcard),
        hsla_hex(p.text_primary),
        hsla_hex(p.text_muted),
        hsla_hex(p.hairline_strong),
    );
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><rect width="{w}" height="{h}" rx="10" fill="{bg}"/><text x="20" y="30" fill="{fg}" font-family="sans-serif" font-size="15" font-weight="600">{}</text>"#,
        esc(title)
    );
    if kind == ChartKind::Pie {
        paint_pie_svg(
            &mut svg,
            series,
            inner_radius,
            (w * 0.34, h * 0.54),
            104.0,
            p,
            (&fg, &muted, &bg),
        );
    } else if supports_png_export(kind) {
        let rect = (66.0, 52.0, w - 90.0, h - 108.0);
        paint_cartesian_svg(
            &mut svg,
            kind,
            bar_mode,
            series,
            ordered_labels,
            rect,
            (&muted, &grid),
        );
        let mut lx = 20.0_f32;
        for (s, c) in series.iter().take(6) {
            let _ = write!(
                svg,
                r#"<rect x="{lx:.1}" y="{:.1}" width="10" height="10" rx="2" fill="{}"/><text x="{:.1}" y="{:.1}" fill="{muted}" font-family="sans-serif" font-size="11">{}</text>"#,
                h - 24.0,
                hsla_hex(*c),
                lx + 14.0,
                h - 15.0,
                esc(&s.name)
            );
            lx += (s.name.len() as f32 * 6.5 + 34.0).min(130.0);
        }
    }
    svg.push_str("</svg>");
    svg
}

fn paint_pie_svg(
    svg: &mut String,
    series: &[(ChartSeries, Hsla)],
    inner_ratio: f32,
    (cx, cy): (f32, f32),
    r: f32,
    p: SagePalette,
    (fg, muted, bg): (&str, &str, &str),
) {
    let Some((first, _)) = series.first() else {
        return;
    };
    let pts: Vec<_> = first.data.iter().filter(|pt| pt.value > 0.0).collect();
    let total: f64 = pts.iter().map(|pt| pt.value).sum();
    if total <= 0.0 {
        return;
    }
    let mut angle = -std::f32::consts::FRAC_PI_2;
    for (i, pt) in pts.iter().enumerate() {
        let sweep = (pt.value / total) as f32 * std::f32::consts::TAU;
        let fill = hsla_hex(widget_palette_color(&p, i));
        if pts.len() == 1 || sweep >= std::f32::consts::TAU - 0.001 {
            let _ = write!(
                svg,
                r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{r:.1}" fill="{fill}"/>"#
            );
        } else {
            let next = angle + sweep;
            let (x1, y1) = (cx + r * angle.cos(), cy + r * angle.sin());
            let (x2, y2) = (cx + r * next.cos(), cy + r * next.sin());
            let large = u8::from(sweep > std::f32::consts::PI);
            let _ = write!(
                svg,
                r#"<path d="M {cx:.1} {cy:.1} L {x1:.1} {y1:.1} A {r:.1} {r:.1} 0 {large} 1 {x2:.1} {y2:.1} Z" fill="{fill}"/>"#
            );
            angle = next;
        }
        let ly = 96.0 + i as f32 * 22.0;
        let pct = pt.value / total * 100.0;
        let _ = write!(
            svg,
            r#"<rect x="410" y="{:.1}" width="10" height="10" rx="2" fill="{fill}"/><text x="426" y="{:.1}" fill="{fg}" font-family="sans-serif" font-size="12">{} ({pct:.1}%)</text>"#,
            ly - 9.0,
            ly,
            esc(&pt.label)
        );
    }
    if inner_ratio > 0.05 {
        let ir = r * inner_ratio.clamp(0.0, 0.85);
        let _ = write!(
            svg,
            r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{ir:.1}" fill="{bg}"/><text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="{fg}" font-family="sans-serif" font-size="16" font-weight="700">{}</text><text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="{muted}" font-family="sans-serif" font-size="11">Total</text>"#,
            cy + 2.0,
            format_compact_number(total, Some(1)),
            cy + 18.0
        );
    }
}

fn cartesian_domain(
    kind: ChartKind,
    bar_mode: BarMode,
    aligned: &[(String, Vec<Option<f64>>)],
    series_len: usize,
) -> (f64, f64) {
    if matches!(kind, ChartKind::Line | ChartKind::Area) {
        return line_area_domain(aligned, kind == ChartKind::Area);
    }
    let (mut lo, mut hi) = (0.0_f64, 0.0_f64);
    if kind == ChartKind::Bar && bar_mode == BarMode::Stacked && series_len > 1 {
        for (_, vals) in aligned {
            let pos: f64 = vals.iter().copied().flatten().filter(|&v| v >= 0.0).sum();
            let neg: f64 = vals.iter().copied().flatten().filter(|&v| v < 0.0).sum();
            lo = lo.min(neg);
            hi = hi.max(pos);
        }
    } else {
        for (_, vals) in aligned {
            for &v in vals.iter().flatten() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }
    if (hi - lo).abs() < f64::EPSILON {
        hi = lo + 1.0;
    }
    (lo, hi)
}

fn paint_cartesian_svg(
    svg: &mut String,
    kind: ChartKind,
    bar_mode: BarMode,
    series: &[(ChartSeries, Hsla)],
    ordered_labels: &[String],
    (px0, py0, pw, ph): (f32, f32, f32, f32),
    (muted, grid): (&str, &str),
) {
    let refs: Vec<&ChartSeries> = series.iter().map(|(s, _)| s).collect();
    let aligned = align_series_rows_ordered(&refs, ordered_labels);
    if aligned.is_empty() {
        return;
    }
    let (lo, hi) = cartesian_domain(kind, bar_mode, &aligned, series.len());
    let map_y = |v: f64| py0 + ph - ((v - lo) / (hi - lo)) as f32 * ph;
    let zero_y = map_y(0.0);
    for i in 0..=4 {
        let frac = i as f64 / 4.0;
        let y = py0 + ph * frac as f32;
        let tick = hi - (hi - lo) * frac;
        let _ = write!(
            svg,
            r#"<line x1="{px0}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{grid}" stroke-dasharray="4 3"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="{muted}" font-family="sans-serif" font-size="11">{}</text>"#,
            px0 + pw,
            px0 - 8.0,
            y + 4.0,
            esc(&format_compact_number(
                tick,
                (tick.abs() >= 1_000.0).then_some(1),
            ))
        );
    }
    if lo < 0.0 && hi > 0.0 {
        let _ = write!(
            svg,
            r#"<line x1="{px0}" y1="{zero_y:.1}" x2="{:.1}" y2="{zero_y:.1}" stroke="{muted}" stroke-opacity="0.5"/>"#,
            px0 + pw
        );
    }
    let step = pw / aligned.len() as f32;
    for (i, (lbl, _)) in aligned.iter().enumerate() {
        if i.is_multiple_of((aligned.len() / 8).max(1)) {
            let lx = px0 + i as f32 * step + step * 0.5;
            let _ = write!(
                svg,
                r#"<text x="{lx:.1}" y="{:.1}" text-anchor="middle" fill="{muted}" font-family="sans-serif" font-size="11">{}</text>"#,
                py0 + ph + 18.0,
                esc(lbl)
            );
        }
    }
    if kind == ChartKind::Bar {
        let sn = series.len().max(1);
        for (li, (_, vals)) in aligned.iter().enumerate() {
            let (mut pos_acc, mut neg_acc) = (0.0_f64, 0.0_f64);
            let band_w = (step * 0.72).max(6.0);
            let gx = px0 + li as f32 * step + (step - band_w) * 0.5;
            for (si, (_, color)) in series.iter().enumerate() {
                let Some(val) = vals.get(si).copied().flatten() else {
                    continue;
                };
                let (bx, y0, y1, bw) = if bar_mode == BarMode::Stacked && sn > 1 {
                    let (a, b) = if val >= 0.0 {
                        pos_acc += val;
                        (pos_acc - val, pos_acc)
                    } else {
                        neg_acc += val;
                        (neg_acc - val, neg_acc)
                    };
                    (gx, map_y(a), map_y(b), band_w)
                } else {
                    let sub = (band_w / sn as f32 - 2.0).max(3.0);
                    (gx + si as f32 * (sub + 2.0), zero_y, map_y(val), sub)
                };
                let _ = write!(
                    svg,
                    r#"<rect x="{bx:.1}" y="{:.1}" width="{bw:.1}" height="{:.1}" rx="3" fill="{}"/>"#,
                    y0.min(y1),
                    (y0 - y1).abs().max(1.0),
                    hsla_hex(*color)
                );
            }
        }
    } else {
        for (si, (_, color)) in series.iter().enumerate() {
            let hex = hsla_hex(*color);
            let indexed: Vec<(usize, Option<f64>)> = aligned
                .iter()
                .enumerate()
                .map(|(i, (_, vals))| (i, vals.get(si).copied().flatten()))
                .collect();
            for run in contiguous_runs(&indexed) {
                let coords: Vec<(f32, f32)> = run
                    .into_iter()
                    .map(|(i, v)| (px0 + i as f32 * step + step * 0.5, map_y(v)))
                    .collect();
                if coords.len() >= 2 {
                    let pts = coords
                        .iter()
                        .map(|(x, y)| format!("{x:.1},{y:.1}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if kind == ChartKind::Area {
                        let (x0, x1) = (coords[0].0, coords[coords.len() - 1].0);
                        let _ = write!(
                            svg,
                            r#"<polygon fill="{hex}" fill-opacity="0.22" points="{x0:.1},{zero_y:.1} {pts} {x1:.1},{zero_y:.1}"/>"#
                        );
                    }
                    let _ = write!(
                        svg,
                        r#"<polyline fill="none" stroke="{hex}" stroke-width="2.5" points="{pts}"/>"#
                    );
                }
                for (x, y) in coords {
                    let _ = write!(
                        svg,
                        r#"<circle cx="{x:.1}" cy="{y:.1}" r="3" fill="{hex}"/>"#
                    );
                }
            }
        }
    }
}

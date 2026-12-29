//! Pure-Rust CSV and HiDPI PNG export for Tier 1 widget tables and native charts (0 MB Chromium).

use std::fmt::Write as _;

use gpui::{App, AppContext as _, Entity, Hsla, Window};
use sage_core::widget_spec::{BarMode, ChartKind, ChartSeries};

use super::state::format_compact_number;
use crate::mermaid::export::{export_raw_bytes, sanitize_filename_stem};
use crate::mermaid::rasterize_diagram_for_export;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::toast;

pub(crate) fn serialize_csv(columns: &[String], rows: &[&[String]]) -> Vec<u8> {
    let mut out = String::new();
    let push_row = |buf: &mut String, cells: &[String]| {
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                buf.push(',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                buf.push('"');
                buf.push_str(&cell.replace('"', "\"\""));
                buf.push('"');
            } else {
                buf.push_str(cell);
            }
        }
        buf.push('\n');
    };
    push_row(&mut out, columns);
    for row in rows {
        push_row(&mut out, row);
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
    p: SagePalette,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let svg = build_chart_svg(kind, bar_mode, inner_radius, title, &series, p);
    let name = format!("{}.png", sanitize_filename_stem(title));
    let (scale, renderer, dark) = (window.scale_factor().max(2.0), cx.svg_renderer(), p.is_dark);
    let owner = crate::native_dialog::extract_win32_hwnd(window);
    let folder = default_dir(&state, cx);
    cx.spawn(async move |cx| {
        let Some(path) = crate::native_dialog::prompt_save_path_with_filter(
            owner,
            folder,
            name,
            crate::native_dialog::PNG_SAVE_FILTER,
            cx,
        )
        .await
        else {
            return;
        };
        let written = cx.background_spawn(async move {
            let drawn = rasterize_diagram_for_export(&svg, true, dark, scale, &renderer)?;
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
    let rgba = c.to_rgb();
    format!(
        "#{:02x}{:02x}{:02x}",
        (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Builds a crisp standalone SVG snapshot of a native chart for HiDPI PNG export.
pub(crate) fn build_chart_svg(
    kind: ChartKind,
    bar_mode: BarMode,
    inner_radius: f32,
    title: &str,
    series: &[(ChartSeries, Hsla)],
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
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
    );
    let _ = write!(
        svg,
        r#"<rect width="{w}" height="{h}" rx="10" fill="{bg}"/>"#
    );
    let _ = write!(
        svg,
        r#"<text x="20" y="30" fill="{fg}" font-family="sans-serif" font-size="15" font-weight="600">{}</text>"#,
        esc(title)
    );
    let (px0, py0, pw, ph) = (56.0_f32, 52.0_f32, w - 80.0, h - 108.0);
    if kind == ChartKind::Pie {
        paint_pie_svg(
            &mut svg,
            series,
            inner_radius,
            (w * 0.36, h * 0.54),
            104.0,
            &fg,
            &muted,
            &bg,
        );
    } else {
        for i in 0..=4 {
            let y = py0 + ph * (i as f32 / 4.0);
            let _ = write!(
                svg,
                r#"<line x1="{px0}" y1="{y:.1}" x2="{:.1}" y2="{y:.1}" stroke="{grid}" stroke-dasharray="4 3"/>"#,
                px0 + pw
            );
        }
        paint_cartesian_svg(&mut svg, kind, bar_mode, series, (px0, py0, pw, ph), &muted);
    }
    let mut lx = 20.0_f32;
    for (s, c) in series.iter().take(6) {
        let hex = hsla_hex(*c);
        let _ = write!(
            svg,
            r#"<rect x="{lx:.1}" y="{:.1}" width="10" height="10" rx="2" fill="{hex}"/><text x="{:.1}" y="{:.1}" fill="{muted}" font-family="sans-serif" font-size="11">{}</text>"#,
            h - 24.0,
            lx + 14.0,
            h - 15.0,
            esc(&s.name)
        );
        lx += (s.name.len() as f32 * 6.5 + 34.0).min(130.0);
    }
    svg.push_str("</svg>");
    svg
}

#[expect(
    clippy::too_many_arguments,
    reason = "pie SVG builder threads series, geometry, and theme hex colors"
)]
fn paint_pie_svg(
    svg: &mut String,
    series: &[(ChartSeries, Hsla)],
    inner_ratio: f32,
    (cx, cy): (f32, f32),
    r: f32,
    fg: &str,
    muted: &str,
    bg: &str,
) {
    let Some((first, _)) = series.first() else {
        return;
    };
    let pts: Vec<_> = first.data.iter().filter(|pt| pt.value > 0.0).collect();
    let total: f64 = pts.iter().map(|pt| pt.value).sum();
    if total <= 0.0 {
        return;
    }
    let colors = [
        "#4B8CE6", "#22C55E", "#A855F7", "#F59E0B", "#EC4899", "#38BDF8",
    ];
    let mut angle = -std::f32::consts::FRAC_PI_2;
    for (i, pt) in pts.iter().enumerate() {
        let sweep = (pt.value / total) as f32 * std::f32::consts::TAU;
        let next = angle + sweep;
        let (x1, y1) = (cx + r * angle.cos(), cy + r * angle.sin());
        let (x2, y2) = (cx + r * next.cos(), cy + r * next.sin());
        let large = u8::from(sweep > std::f32::consts::PI);
        let fill = colors[i % colors.len()];
        let _ = write!(
            svg,
            r#"<path d="M {cx:.1} {cy:.1} L {x1:.1} {y1:.1} A {r:.1} {r:.1} 0 {large} 1 {x2:.1} {y2:.1} Z" fill="{fill}"/>"#
        );
        let ly = 96.0 + i as f32 * 22.0;
        let pct = pt.value / total * 100.0;
        let _ = write!(
            svg,
            r#"<rect x="420" y="{:.1}" width="10" height="10" rx="2" fill="{fill}"/><text x="436" y="{:.1}" fill="{fg}" font-family="sans-serif" font-size="12">{} ({pct:.1}%)</text>"#,
            ly - 9.0,
            ly,
            esc(&pt.label)
        );
        angle = next;
    }
    if inner_ratio > 0.05 {
        let ir = r * inner_ratio.clamp(0.0, 0.85);
        let _ = write!(
            svg,
            r#"<circle cx="{cx:.1}" cy="{cy:.1}" r="{ir:.1}" fill="{bg}"/>"#
        );
        let _ = write!(
            svg,
            r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="{fg}" font-family="sans-serif" font-size="16" font-weight="700">{}</text><text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="{muted}" font-family="sans-serif" font-size="11">Total</text>"#,
            cy + 2.0,
            format_compact_number(total, Some(1)),
            cy + 18.0
        );
    }
}

fn paint_cartesian_svg(
    svg: &mut String,
    kind: ChartKind,
    bar_mode: BarMode,
    series: &[(ChartSeries, Hsla)],
    (px0, py0, pw, ph): (f32, f32, f32, f32),
    muted: &str,
) {
    let mut labels: Vec<String> = Vec::new();
    for (s, _) in series {
        for pt in &s.data {
            if !labels.contains(&pt.label) {
                labels.push(pt.label.clone());
            }
        }
    }
    if labels.is_empty() {
        return;
    }
    let max_v = series
        .iter()
        .flat_map(|(s, _)| s.data.iter().map(|pt| pt.high.unwrap_or(pt.value).max(0.0)))
        .fold(1.0_f64, f64::max);
    let max_v = if kind == ChartKind::Bar && bar_mode == BarMode::Stacked && series.len() > 1 {
        labels
            .iter()
            .map(|lbl| {
                series
                    .iter()
                    .filter_map(|(s, _)| {
                        s.data
                            .iter()
                            .find(|p| &p.label == lbl)
                            .map(|p| p.value.max(0.0))
                    })
                    .sum::<f64>()
            })
            .fold(1.0_f64, f64::max)
    } else {
        max_v
    };
    let step = pw / labels.len() as f32;
    for (i, lbl) in labels.iter().enumerate() {
        if i.is_multiple_of((labels.len() / 8).max(1)) {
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
        for (li, lbl) in labels.iter().enumerate() {
            let mut acc = 0.0_f64;
            let band_w = (step * 0.72).max(6.0);
            let gx = px0 + li as f32 * step + (step - band_w) * 0.5;
            for (si, (s, color)) in series.iter().enumerate() {
                let val = s
                    .data
                    .iter()
                    .find(|p| &p.label == lbl)
                    .map_or(0.0, |p| p.value.max(0.0));
                let bh = (val / max_v) as f32 * ph;
                let (bx, by, bw) = if bar_mode == BarMode::Stacked && sn > 1 {
                    let y = py0 + ph - ((acc + val) / max_v) as f32 * ph;
                    acc += val;
                    (gx, y, band_w)
                } else {
                    let sub = (band_w / sn as f32 - 2.0).max(3.0);
                    (gx + si as f32 * (sub + 2.0), py0 + ph - bh, sub)
                };
                let _ = write!(
                    svg,
                    r#"<rect x="{bx:.1}" y="{by:.1}" width="{bw:.1}" height="{:.1}" rx="3" fill="{}"/>"#,
                    bh.max(1.0),
                    hsla_hex(*color)
                );
            }
        }
    } else {
        for (s, color) in series {
            let hex = hsla_hex(*color);
            let pts: String = s
                .data
                .iter()
                .enumerate()
                .map(|(i, pt)| {
                    let x = px0 + i as f32 * step + step * 0.5;
                    let y = py0 + ph - (pt.value.max(0.0) / max_v) as f32 * ph;
                    format!("{x:.1},{y:.1}")
                })
                .collect::<Vec<_>>()
                .join(" ");
            let _ = write!(
                svg,
                r#"<polyline fill="none" stroke="{hex}" stroke-width="2.5" points="{pts}"/>"#
            );
        }
    }
}

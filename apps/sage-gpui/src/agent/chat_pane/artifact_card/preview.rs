//! Bounded compact inline preview extraction for chat artifact cards.
//!
//! Previews are extracted once per artifact revision into a tiny [`ArtifactCardPreview`] summary
//! (zero megabyte clones per frame).

use sage_core::text::clip_utf8;
use sage_core::widget_spec::{
    ChartKind, KpiAggregate, KpiCompute, WidgetNode, parse_partial_widget,
};

use crate::mermaid::detect_mermaid_kind;
use crate::mermaid::viewers::parse_csv;
use crate::widgets::state::{format_compact_number, format_plain_number};

const MAX_INLINE_DIAGRAM_BYTES: usize = 32 * 1024;
const MAX_INLINE_IMAGE_DATA_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactCardPreview {
    Widget {
        kpis: Vec<(String, String, Option<String>)>,
        bars: Vec<(String, f64)>,
        tags: Vec<String>,
    },
    Csv {
        rows: usize,
        cols: usize,
        headers: Vec<String>,
        sample_rows: Vec<Vec<String>>,
    },
    Snippet {
        lines: Vec<String>,
        meta: Option<String>,
        is_code: bool,
    },
    Diagram {
        source: String,
        is_svg: bool,
        diagram_kind: String,
    },
    Image {
        data_url: String,
    },
}

/// Extracts a tiny bounded preview summary from an artifact's text content.
pub fn extract_artifact_preview(
    kind: &str,
    language: Option<&str>,
    body: &str,
) -> Option<ArtifactCardPreview> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    match kind {
        "Widget" => extract_widget_preview(trimmed),
        "CSV" => extract_csv_preview(trimmed, language),
        "Mermaid" | "Diagram" | "SVG" => {
            if trimmed.len() > MAX_INLINE_DIAGRAM_BYTES {
                return None;
            }
            let is_svg = kind == "SVG" || trimmed.starts_with("<svg");
            let diagram_kind = if is_svg {
                "SVG".to_owned()
            } else {
                detect_mermaid_kind(trimmed).unwrap_or("Diagram").to_owned()
            };
            Some(ArtifactCardPreview::Diagram {
                source: trimmed.to_owned(),
                is_svg,
                diagram_kind,
            })
        }
        "Image" => (trimmed.starts_with("data:") && trimmed.len() <= MAX_INLINE_IMAGE_DATA_BYTES)
            .then(|| ArtifactCardPreview::Image {
                data_url: trimmed.to_owned(),
            }),
        "HTML" => None,
        "Code" => extract_code_preview(trimmed, language),
        _ => extract_markdown_preview(trimmed),
    }
}

fn extract_widget_preview(raw: &str) -> Option<ArtifactCardPreview> {
    let preview = parse_partial_widget(raw)?;
    let (mut kpis, mut bars, mut tags) = (Vec::new(), Vec::new(), Vec::new());
    let mut controls = 0usize;
    collect_widget_summary(
        &preview.spec.root,
        &mut kpis,
        &mut bars,
        &mut tags,
        &mut controls,
    );
    if controls > 0 {
        tags.push(if controls == 1 {
            "1 filter".into()
        } else {
            format!("{controls} filters")
        });
    }
    tags.dedup();
    tags.truncate(4);
    (!kpis.is_empty() || !bars.is_empty() || !tags.is_empty())
        .then_some(ArtifactCardPreview::Widget { kpis, bars, tags })
}

fn collect_widget_summary(
    node: &WidgetNode,
    kpis: &mut Vec<(String, String, Option<String>)>,
    bars: &mut Vec<(String, f64)>,
    tags: &mut Vec<String>,
    controls: &mut usize,
) {
    match node {
        WidgetNode::Stack { children, .. }
        | WidgetNode::Grid { children, .. }
        | WidgetNode::Card { children, .. } => {
            for c in children {
                collect_widget_summary(c, kpis, bars, tags, controls);
            }
        }
        WidgetNode::Tabs { tabs, .. } => {
            for t in tabs {
                for c in &t.children {
                    collect_widget_summary(c, kpis, bars, tags, controls);
                }
            }
        }
        WidgetNode::Kpi {
            label,
            value,
            delta,
            compute,
            ..
        } if kpis.len() < 3 => {
            let shown = compute
                .as_ref()
                .map_or_else(|| value.clone(), default_kpi_value);
            kpis.push((
                clip_utf8(label, 28).to_owned(),
                clip_utf8(&shown, 20).to_owned(),
                delta.as_deref().map(|d| clip_utf8(d, 18).to_owned()),
            ));
        }
        WidgetNode::Chart {
            chart_type,
            inner_radius,
            series,
            ..
        } => {
            let tag = match chart_type {
                ChartKind::Pie if inner_radius.unwrap_or(0.52) >= 0.35 => "Donut",
                ChartKind::Bar => "Bar",
                ChartKind::Line => "Line",
                ChartKind::Area => "Area",
                ChartKind::Pie => "Pie",
                ChartKind::Radar => "Radar",
                ChartKind::Candlestick => "OHLC",
                ChartKind::Sankey => "Sankey",
            };
            tags.push(tag.to_owned());
            if bars.is_empty()
                && let Some(first) = series.first()
            {
                for pt in first.data.iter().take(8) {
                    let v = pt.close.unwrap_or(pt.value);
                    if v.is_finite() {
                        bars.push((clip_utf8(&pt.label, 10).to_owned(), v.max(0.0)));
                    }
                }
            }
        }
        WidgetNode::Table { rows, .. } => tags.push(format!("{} rows", rows.len())),
        WidgetNode::Select { .. }
        | WidgetNode::Slider { .. }
        | WidgetNode::Toggle { .. }
        | WidgetNode::Search { .. } => *controls += 1,
        _ => {}
    }
}

fn default_kpi_value(c: &KpiCompute) -> String {
    let vals: Vec<f64> = c.values.iter().map(|d| d.value).collect();
    let agg = match c.op {
        KpiAggregate::Sum => vals.iter().sum(),
        KpiAggregate::Avg => {
            if vals.is_empty() {
                0.0
            } else {
                vals.iter().sum::<f64>() / vals.len() as f64
            }
        }
        KpiAggregate::Count => vals.len() as f64,
        KpiAggregate::Min => vals.iter().copied().fold(f64::INFINITY, f64::min),
        KpiAggregate::Max => vals.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    };
    let agg = if agg.is_finite() { agg } else { 0.0 };
    let body = if c.compact.unwrap_or(false) {
        format_compact_number(agg, c.decimals)
    } else {
        format_plain_number(agg)
    };
    format!(
        "{}{body}{}",
        c.prefix.as_deref().unwrap_or(""),
        c.suffix.as_deref().unwrap_or("")
    )
}

fn extract_csv_preview(raw: &str, language: Option<&str>) -> Option<ArtifactCardPreview> {
    let delim = language
        .is_some_and(|l| l.eq_ignore_ascii_case("tsv"))
        .then_some('\t');
    let table = parse_csv(clip_utf8(raw, 16 * 1024), delim);
    if table.headers.is_empty() {
        return None;
    }
    let headers = table
        .headers
        .iter()
        .take(4)
        .map(|h| clip_utf8(h, 24).to_owned())
        .collect();
    let sample_rows = table
        .rows
        .iter()
        .take(2)
        .map(|r| {
            r.iter()
                .take(4)
                .map(|c| clip_utf8(c, 24).to_owned())
                .collect()
        })
        .collect();
    Some(ArtifactCardPreview::Csv {
        rows: table.rows.len(),
        cols: table.headers.len(),
        headers,
        sample_rows,
    })
}

fn extract_code_preview(raw: &str, language: Option<&str>) -> Option<ArtifactCardPreview> {
    let line_count = raw.lines().count();
    let lines: Vec<String> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(3)
        .map(|l| clip_utf8(l.trim_end(), 64).to_owned())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let lang = language
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "text");
    let meta = Some(match lang {
        Some(l) => format!("{l} · {line_count} lines"),
        None => format!("{line_count} lines"),
    });
    Some(ArtifactCardPreview::Snippet {
        lines,
        meta,
        is_code: true,
    })
}

fn extract_markdown_preview(raw: &str) -> Option<ArtifactCardPreview> {
    let mut headings = 0usize;
    let mut lines = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("```") || t.starts_with("---") {
            continue;
        }
        if t.starts_with('#') {
            headings += 1;
        }
        if lines.len() < 2 {
            let clean = t.trim_start_matches(['#', '-', '*', '>', ' ']).trim();
            if !clean.is_empty() {
                lines.push(clip_utf8(clean, 84).to_owned());
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    let meta = (headings > 0).then(|| {
        if headings == 1 {
            "1 section".to_owned()
        } else {
            format!("{headings} sections")
        }
    });
    Some(ArtifactCardPreview::Snippet {
        lines,
        meta,
        is_code: false,
    })
}

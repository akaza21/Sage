//! Bounded compact inline preview extraction for chat artifact cards.
//!
//! Previews are extracted once per artifact revision into a tiny [`ArtifactCardPreview`] summary
//! (zero megabyte clones per frame).

use sage_core::text::clip_utf8;
use sage_core::widget_spec::{ChartKind, WidgetNode, parse_partial_widget};

use sage_gpui_diagrams::mermaid::detect_mermaid_kind;
use sage_gpui_diagrams::widgets::state::WidgetLocalState;

const MAX_INLINE_DIAGRAM_BYTES: usize = 32 * 1024;
const MAX_INLINE_IMAGE_DATA_BYTES: usize = 256 * 1024;
const MAX_CSV_COUNT_BYTES: usize = 8 * 1024 * 1024;
const MAX_CSV_PREVIEW_COLS: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactCardPreview {
    Widget {
        kpis: Vec<(String, String, Option<String>)>,
        bars: Vec<(String, f64)>,
        tags: Vec<String>,
    },
    Csv {
        rows: Option<usize>,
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
    extract_artifact_preview_with_truncation(kind, language, body, false)
}

pub(super) fn extract_artifact_preview_with_truncation(
    kind: &str,
    language: Option<&str>,
    body: &str,
    truncated_input: bool,
) -> Option<ArtifactCardPreview> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    match kind {
        "Widget" => (!truncated_input)
            .then(|| extract_widget_preview(trimmed))
            .flatten(),
        "CSV" => extract_csv_preview(trimmed, language, truncated_input),
        "Mermaid" | "Diagram" | "SVG" => {
            if truncated_input || trimmed.len() > MAX_INLINE_DIAGRAM_BYTES {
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
        "Image" => (!truncated_input
            && trimmed.starts_with("data:")
            && trimmed.len() <= MAX_INLINE_IMAGE_DATA_BYTES)
            .then(|| ArtifactCardPreview::Image {
                data_url: trimmed.to_owned(),
            }),
        "HTML" | "Audio" | "Video" => None,
        "Code" => extract_code_preview(trimmed, language, truncated_input),
        _ => extract_markdown_preview(trimmed, truncated_input),
    }
}

fn extract_widget_preview(raw: &str) -> Option<ArtifactCardPreview> {
    let preview = parse_partial_widget(raw)?;
    let initial = WidgetLocalState::with_initial_controls(&preview.spec.root);
    let (mut kpis, mut bars, mut tags) = (Vec::new(), Vec::new(), Vec::new());
    let mut controls = 0usize;
    collect_widget_summary(
        &preview.spec.root,
        &initial,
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
    initial: &WidgetLocalState,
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
                collect_widget_summary(c, initial, kpis, bars, tags, controls);
            }
        }
        WidgetNode::Tabs { tabs, .. } => {
            for t in tabs {
                for c in &t.children {
                    collect_widget_summary(c, initial, kpis, bars, tags, controls);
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
                .map_or_else(|| value.clone(), |c| initial.eval_kpi(c));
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
            filter_key,
            toggle_series_key,
            scale_key,
            min_value_key,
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
            if bars.is_empty() {
                let filtered = initial.filter_series(
                    series,
                    filter_key.as_deref(),
                    toggle_series_key.as_deref(),
                    scale_key.as_deref(),
                    min_value_key.as_deref(),
                );
                if let Some(first) = filtered.iter().find(|s| !s.data.is_empty()) {
                    for pt in first.data.iter().take(8) {
                        let v = pt.close.unwrap_or(pt.value);
                        if v.is_finite() {
                            bars.push((clip_utf8(&pt.label, 10).to_owned(), v.max(0.0)));
                        }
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

fn detect_csv_delimiter(input: &str) -> char {
    let first = input.lines().find(|line| !line.trim().is_empty());
    let unquoted = || first.unwrap_or("").split('"').step_by(2);
    let count = |d| unquoted().map(|part| part.matches(d).count()).sum();
    let (tabs, commas): (usize, usize) = (count('\t'), count(','));
    if tabs > commas { '\t' } else { ',' }
}

fn extract_csv_preview(
    raw: &str,
    language: Option<&str>,
    truncated_input: bool,
) -> Option<ArtifactCardPreview> {
    let input = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let delim = if language.is_some_and(|l| l.eq_ignore_ascii_case("tsv")) {
        '\t'
    } else {
        detect_csv_delimiter(input)
    };
    let count_truncated = truncated_input || input.len() > MAX_CSV_COUNT_BYTES;
    let scan = clip_utf8(input, MAX_CSV_COUNT_BYTES);

    let (mut headers, mut sample_rows) = (Vec::new(), Vec::<Vec<String>>::new());
    let (mut total_cols, mut data_rows, mut rec_idx) = (0usize, 0usize, 0usize);
    let (mut row, mut field, mut col_count) = (Vec::new(), String::new(), 0usize);
    let (mut in_quotes, mut at_start, mut has_content) = (false, true, false);
    let mut chars = scan.chars().peekable();
    let clip = |s: String| clip_utf8(&s, 24).to_owned();
    let mut commit = |rec_idx: &mut usize, row: &mut Vec<String>, cols: usize| {
        total_cols = total_cols.max(cols).min(MAX_CSV_PREVIEW_COLS);
        if *rec_idx == 0 {
            headers = row.drain(..).map(clip).collect();
        } else {
            data_rows += 1;
            if sample_rows.len() < 2 {
                sample_rows.push(row.drain(..).map(clip).collect());
            } else {
                row.clear();
            }
        }
        *rec_idx += 1;
    };

    while let Some(ch) = chars.next() {
        let keep = rec_idx < 3 && col_count < 4;
        match ch {
            '"' if in_quotes => {
                in_quotes = chars.next_if_eq(&'"').is_some();
                if in_quotes && keep {
                    field.push('"');
                }
            }
            _ if in_quotes => {
                has_content = true;
                if keep {
                    field.push(ch);
                }
            }
            '"' if at_start => (in_quotes, at_start, has_content) = (true, false, true),
            _ if ch == delim || matches!(ch, '\r' | '\n') => {
                at_start = true;
                if keep {
                    row.push(std::mem::take(&mut field));
                } else {
                    field.clear();
                }
                col_count += 1;
                if ch == delim {
                    has_content = true;
                    continue;
                }
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                if has_content || col_count > 1 || chars.peek().is_some() {
                    commit(&mut rec_idx, &mut row, col_count);
                } else {
                    row.clear();
                }
                (col_count, has_content) = (0, false);
            }
            _ => {
                (has_content, at_start) = (true, false);
                if keep {
                    field.push(ch);
                }
            }
        }
    }
    if has_content || col_count > 0 {
        if rec_idx < 3 && col_count < 4 {
            row.push(std::mem::take(&mut field));
        }
        if !count_truncated || rec_idx < 3 {
            commit(&mut rec_idx, &mut row, col_count + 1);
        }
    }
    if headers.is_empty() || total_cols == 0 {
        return None;
    }
    let slots = total_cols.min(4);
    for r in &mut sample_rows {
        r.resize(slots, String::new());
    }
    Some(ArtifactCardPreview::Csv {
        rows: (!count_truncated).then_some(data_rows),
        cols: total_cols,
        headers,
        sample_rows,
    })
}

fn extract_code_preview(
    raw: &str,
    language: Option<&str>,
    truncated_input: bool,
) -> Option<ArtifactCardPreview> {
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
    let meta = match (lang, truncated_input) {
        (Some(l), true) => Some(l.to_owned()),
        (None, true) => None,
        (Some(l), false) => Some(format!("{l} · {line_count} lines")),
        (None, false) => Some(format!("{line_count} lines")),
    };
    Some(ArtifactCardPreview::Snippet {
        lines,
        meta,
        is_code: true,
    })
}

fn extract_markdown_preview(raw: &str, truncated_input: bool) -> Option<ArtifactCardPreview> {
    let mut headings = 0usize;
    let mut lines = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("```") || t.starts_with("---") {
            continue;
        }
        if !truncated_input && t.starts_with('#') {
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
    let meta = (!truncated_input && headings > 0).then(|| {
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

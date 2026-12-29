//! Chart, KPI-compute, and reactive control validators for [`crate::widget_spec`].

use super::security::{bounds, validate_opt_text, validate_req_text, validate_text};
use super::types::{
    ChartKind, ChartSeries, KpiCompute, MAX_BIND_KEY_CHARS, MAX_CHART_HEIGHT_PX, MAX_CHART_POINTS,
    MAX_CHART_SERIES, MAX_CONTROL_OPTIONS, MAX_KPI_VALUES, MAX_SHORT_TEXT_CHARS,
    MIN_CHART_HEIGHT_PX, WidgetSpecError,
};

pub(super) fn validate_bind_key(field: &'static str, key: &str) -> Result<(), WidgetSpecError> {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_BIND_KEY_CHARS
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(bounds(
            field,
            "bind_key must be 1..=64 ASCII [A-Za-z0-9_-] chars",
        ));
    }
    Ok(())
}

pub(super) fn validate_kpi(
    label: &str,
    value: &str,
    delta: Option<&str>,
    compute: Option<&KpiCompute>,
) -> Result<(), WidgetSpecError> {
    validate_req_text("kpi.label", label, MAX_SHORT_TEXT_CHARS)?;
    if compute.is_none() {
        validate_req_text("kpi.value", value, MAX_SHORT_TEXT_CHARS)?;
    } else {
        validate_text("kpi.value", value, MAX_SHORT_TEXT_CHARS)?;
    }
    validate_opt_text("kpi.delta", delta, MAX_SHORT_TEXT_CHARS)?;
    let Some(c) = compute else { return Ok(()) };
    if c.values.len() > MAX_KPI_VALUES {
        return Err(bounds(
            "kpi.compute.values",
            format!("exceeds {MAX_KPI_VALUES}"),
        ));
    }
    for d in &c.values {
        if !d.value.is_finite() {
            return Err(bounds("kpi.compute.values", "values must be finite"));
        }
        validate_opt_text(
            "kpi.compute.group",
            d.group.as_deref(),
            MAX_SHORT_TEXT_CHARS,
        )?;
    }
    for key in [&c.filter_key, &c.toggle_key, &c.scale_key, &c.min_value_key]
        .into_iter()
        .flatten()
    {
        validate_bind_key("kpi.compute.bind_key", key)?;
    }
    validate_opt_text("kpi.compute.prefix", c.prefix.as_deref(), 16)?;
    validate_opt_text("kpi.compute.suffix", c.suffix.as_deref(), 16)?;
    if c.decimals.is_some_and(|d| d > 4) {
        return Err(bounds("kpi.compute.decimals", "must be <= 4"));
    }
    Ok(())
}

pub(super) fn validate_select(
    bind_key: &str,
    label: Option<&str>,
    options: &[String],
    default: Option<&str>,
) -> Result<(), WidgetSpecError> {
    validate_bind_key("select.bind_key", bind_key)?;
    validate_opt_text("select.label", label, MAX_SHORT_TEXT_CHARS)?;
    if options.is_empty() || options.len() > MAX_CONTROL_OPTIONS {
        return Err(bounds(
            "select.options",
            format!("must contain 1..={MAX_CONTROL_OPTIONS} options"),
        ));
    }
    for opt in options {
        validate_req_text("select.options", opt, MAX_SHORT_TEXT_CHARS)?;
    }
    if let Some(def) = default {
        validate_req_text("select.default", def, MAX_SHORT_TEXT_CHARS)?;
        if !options.iter().any(|o| o == def) {
            return Err(bounds(
                "select.default",
                "default must be listed in options",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_slider(
    bind_key: &str,
    label: &str,
    min: f64,
    max: f64,
    step: Option<f64>,
    default: Option<f64>,
    unit: Option<&str>,
) -> Result<(), WidgetSpecError> {
    validate_bind_key("slider.bind_key", bind_key)?;
    validate_req_text("slider.label", label, MAX_SHORT_TEXT_CHARS)?;
    validate_opt_text("slider.unit", unit, 16)?;
    if !min.is_finite() || !max.is_finite() || min >= max {
        return Err(bounds(
            "slider.range",
            "min and max must be finite with min < max",
        ));
    }
    if let Some(s) = step
        && (!s.is_finite() || s <= 0.0 || s > (max - min))
    {
        return Err(bounds(
            "slider.step",
            "must be finite, > 0, and <= max - min",
        ));
    }
    if let Some(d) = default
        && (!d.is_finite() || !(min..=max).contains(&d))
    {
        return Err(bounds("slider.default", "must be finite within min..=max"));
    }
    Ok(())
}

pub(super) fn validate_chart(
    chart_type: ChartKind,
    inner_radius: Option<f32>,
    title: Option<&str>,
    height: Option<u16>,
    series: &[ChartSeries],
) -> Result<(), WidgetSpecError> {
    validate_opt_text("chart.title", title, MAX_SHORT_TEXT_CHARS)?;
    if let Some(r) = inner_radius
        && (!r.is_finite() || !(0.0..=0.85).contains(&r))
    {
        return Err(bounds("chart.inner_radius", "must be finite in 0.0..=0.85"));
    }
    if let Some(h) = height
        && !(MIN_CHART_HEIGHT_PX..=MAX_CHART_HEIGHT_PX).contains(&h)
    {
        return Err(bounds(
            "chart.height",
            format!("must be between {MIN_CHART_HEIGHT_PX} and {MAX_CHART_HEIGHT_PX}"),
        ));
    }
    if matches!(
        chart_type,
        ChartKind::Pie | ChartKind::Candlestick | ChartKind::Sankey
    ) && series.len() > 1
    {
        return Err(bounds(
            "chart.series",
            "this chart type supports at most 1 series",
        ));
    }
    if series.len() > MAX_CHART_SERIES {
        return Err(bounds(
            "chart.series",
            format!("exceeds {MAX_CHART_SERIES} series"),
        ));
    }
    for s in series {
        validate_req_text("chart.series.name", &s.name, MAX_SHORT_TEXT_CHARS)?;
        validate_opt_text(
            "chart.series.group",
            s.group.as_deref(),
            MAX_SHORT_TEXT_CHARS,
        )?;
        if s.data.len() > MAX_CHART_POINTS {
            return Err(bounds(
                "chart.series.data",
                format!("exceeds {MAX_CHART_POINTS} points"),
            ));
        }
        for pt in &s.data {
            validate_req_text("chart.point.label", &pt.label, MAX_SHORT_TEXT_CHARS)?;
            validate_opt_text(
                "chart.point.group",
                pt.group.as_deref(),
                MAX_SHORT_TEXT_CHARS,
            )?;
            if !pt.value.is_finite() {
                return Err(bounds(
                    "chart.point.value",
                    "chart point value must be finite",
                ));
            }
            match chart_type {
                ChartKind::Candlestick => {
                    let (Some(o), Some(h), Some(l), Some(c)) = (pt.open, pt.high, pt.low, pt.close)
                    else {
                        return Err(bounds(
                            "chart.point",
                            "candlestick requires open/high/low/close",
                        ));
                    };
                    if ![o, h, l, c].into_iter().all(f64::is_finite) || l > h {
                        return Err(bounds(
                            "chart.point",
                            "candlestick OHLC must be finite with low <= high",
                        ));
                    }
                }
                ChartKind::Sankey => {
                    let Some(target) = pt.target.as_deref() else {
                        return Err(bounds("chart.point.target", "sankey requires target node"));
                    };
                    validate_req_text("chart.point.target", target, MAX_SHORT_TEXT_CHARS)?;
                    if target == pt.label || pt.value <= 0.0 {
                        return Err(bounds(
                            "chart.point",
                            "sankey link needs value > 0 and label != target",
                        ));
                    }
                }
                ChartKind::Radar if pt.value < 0.0 => {
                    return Err(bounds("chart.point.value", "radar value must be >= 0"));
                }
                _ => validate_opt_text(
                    "chart.point.target",
                    pt.target.as_deref(),
                    MAX_SHORT_TEXT_CHARS,
                )?,
            }
        }
    }
    Ok(())
}

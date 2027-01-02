//! Numeric parsing and compact number formatting for Tier 1 widgets and CSV charts.

pub fn parse_cell_num(cell: &str) -> Option<f64> {
    let raw = cell.trim();
    let (neg, rest) = if let Some(inner) = raw.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        (true, inner.trim())
    } else if let Some(after) = raw.strip_prefix('-') {
        (true, after.trim_start())
    } else {
        (false, raw.strip_prefix('+').map_or(raw, str::trim_start))
    };
    let s = rest.trim_start_matches(['$', '€', '£']);
    if neg && s.starts_with(['-', '+']) {
        return None;
    }
    let (neg, s) = match (neg, s.strip_prefix('-'), s.strip_prefix('+')) {
        (false, Some(after), _) => (true, after.trim_start()),
        (false, _, Some(after)) => (false, after.trim_start()),
        _ => (neg, s),
    };
    let (mult, body) = if let Some(b) = s.strip_suffix('M') {
        (1_000_000.0, b)
    } else if let Some(b) = s.strip_suffix(['K', 'k']) {
        (1_000.0, b)
    } else {
        (1.0, s.strip_suffix('%').unwrap_or(s))
    };
    let core = body.trim().replace(',', "");
    let n = core.parse::<f64>().ok()?;
    let val = if neg { -n.abs() } else { n } * mult;
    (!core.is_empty() && val.is_finite()).then_some(val)
}

pub(crate) fn format_compact_number(v: f64, decimals: Option<u8>) -> String {
    let abs = v.abs();
    let (scaled, unit) = if abs >= 1_000_000_000.0 {
        (v / 1_000_000_000.0, "B")
    } else if abs >= 1_000_000.0 {
        (v / 1_000_000.0, "M")
    } else if abs >= 1_000.0 {
        (v / 1_000.0, "K")
    } else {
        return match decimals {
            Some(d) => format!("{v:.*}", usize::from(d)),
            None => format_plain_number(v),
        };
    };
    let d = usize::from(
        decimals.unwrap_or(if (scaled - scaled.round()).abs() < 0.01 {
            0
        } else {
            2
        }),
    );
    let raw = format!("{scaled:.d$}");
    let trimmed = if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.')
    } else {
        &raw
    };
    format!("{trimmed}{unit}")
}

pub(crate) fn format_plain_number(v: f64) -> String {
    if (v - v.round()).abs() < 0.001 && v.abs() < 1e12 {
        let n = v.round() as i64;
        format_with_commas(n)
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn format_with_commas(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        let left = digits.len() - i;
        if i > 0 && left.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

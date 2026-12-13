//! Pure-Rust RFC 4180 CSV/TSV parser, bounded table model, and column sorting/filtering.

use std::cmp::Ordering;

pub const MAX_CSV_ROWS: usize = 5_000;
pub const MAX_CSV_COLS: usize = 128;
pub const MAX_CSV_BYTES: usize = 2 * 1024 * 1024;

/// Parsed RFC 4180 tabular dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvTable {
    pub delimiter: char,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

impl CsvTable {
    pub fn col_count(&self) -> usize {
        self.headers.len()
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
}

/// Column sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

/// Active column sort specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvSort {
    pub col: usize,
    pub dir: SortDirection,
}

/// Parses RFC 4180 CSV or TSV text with quoted fields, escaped quotes (`""`), embedded newlines,
/// auto-detected delimiter (`,` vs `\t`), and strict row/column/byte caps.
pub fn parse_csv(input: &str, delimiter: Option<char>) -> CsvTable {
    let trimmed = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut truncated = false;
    let slice = if trimmed.len() > MAX_CSV_BYTES {
        truncated = true;
        let mut end = MAX_CSV_BYTES;
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        &trimmed[..end]
    } else {
        trimmed
    };
    let delim = delimiter.unwrap_or_else(|| detect_delimiter(slice));
    let mut all_rows = parse_rfc4180_rows(slice, delim, &mut truncated);
    if all_rows.is_empty() {
        return CsvTable {
            delimiter: delim,
            headers: Vec::new(),
            rows: Vec::new(),
            truncated,
        };
    }
    let mut headers = all_rows.remove(0);
    let col_count = headers
        .len()
        .max(all_rows.iter().map(Vec::len).max().unwrap_or(0))
        .min(MAX_CSV_COLS);
    headers.truncate(col_count);
    while headers.len() < col_count {
        headers.push(format!("Column {}", headers.len() + 1));
    }
    for row in &mut all_rows {
        row.truncate(col_count);
        while row.len() < col_count {
            row.push(String::new());
        }
    }
    CsvTable {
        delimiter: delim,
        headers,
        rows: all_rows,
        truncated,
    }
}

fn detect_delimiter(input: &str) -> char {
    let first = input.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let (mut commas, mut tabs, mut in_quotes) = (0usize, 0usize, false);
    for ch in first.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => commas += 1,
            '\t' if !in_quotes => tabs += 1,
            _ => {}
        }
    }
    if tabs > 0 && tabs > commas { '\t' } else { ',' }
}

fn parse_rfc4180_rows(input: &str, delim: char, truncated: &mut bool) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut chars = input.chars().peekable();
    let max_records = MAX_CSV_ROWS + 1;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if at_field_start && ch == '"' {
            in_quotes = true;
            at_field_start = false;
            continue;
        }
        if ch == delim {
            if row.len() < MAX_CSV_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
                *truncated = true;
            }
            at_field_start = true;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if row.len() < MAX_CSV_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
                *truncated = true;
            }
            if !(row.len() == 1 && row[0].is_empty() && chars.peek().is_none()) {
                rows.push(std::mem::take(&mut row));
                if rows.len() >= max_records {
                    *truncated = true;
                    break;
                }
            } else {
                row.clear();
            }
            at_field_start = true;
        } else {
            field.push(ch);
            at_field_start = false;
        }
    }
    if (!field.is_empty() || !row.is_empty()) && rows.len() < max_records {
        if row.len() < MAX_CSV_COLS {
            row.push(field);
        }
        rows.push(row);
    }
    rows
}

/// Filters rows case-insensitively and sorts matching row indices numerically or lexicographically.
pub fn sort_and_filter_rows(table: &CsvTable, filter: &str, sort: Option<CsvSort>) -> Vec<usize> {
    let needle = filter.trim().to_ascii_lowercase();
    let mut indices: Vec<usize> = table
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            needle.is_empty()
                || row
                    .iter()
                    .any(|cell| cell.to_ascii_lowercase().contains(&needle))
        })
        .map(|(idx, _)| idx)
        .collect();

    if let Some(CsvSort { col, dir }) = sort {
        indices.sort_by(|&a, &b| {
            let va = table.rows[a].get(col).map(String::as_str).unwrap_or("");
            let vb = table.rows[b].get(col).map(String::as_str).unwrap_or("");
            let ord = compare_cells(va, vb).then_with(|| a.cmp(&b));
            match dir {
                SortDirection::Asc => ord,
                SortDirection::Desc => ord.reverse(),
            }
        });
    }
    indices
}

fn compare_cells(a: &str, b: &str) -> Ordering {
    let (ta, tb) = (a.trim(), b.trim());
    if let (Ok(na), Ok(nb)) = (ta.parse::<f64>(), tb.parse::<f64>())
        && na.is_finite()
        && nb.is_finite()
    {
        return na.partial_cmp(&nb).unwrap_or(Ordering::Equal);
    }
    ta.to_ascii_lowercase().cmp(&tb.to_ascii_lowercase())
}

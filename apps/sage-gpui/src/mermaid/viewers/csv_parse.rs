use std::cmp::Ordering;

use sage_core::text::clip_utf8;

const MAX_CSV_ROWS: usize = 5_000;
const MAX_CSV_COLS: usize = 128;
const MAX_CSV_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvTable {
    pub delimiter: char,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    pub(super) const fn arrow(self) -> &'static str {
        match self {
            Self::Asc => " ▲",
            Self::Desc => " ▼",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CsvSort {
    pub col: usize,
    pub dir: SortDirection,
}

impl CsvSort {
    pub(super) fn after_click(sort: Option<Self>, col: usize) -> Option<Self> {
        let dir = match sort.filter(|sort| sort.col == col).map(|sort| sort.dir) {
            None => SortDirection::Asc,
            Some(SortDirection::Asc) => SortDirection::Desc,
            Some(SortDirection::Desc) => return None,
        };
        Some(Self { col, dir })
    }
}

pub fn parse_csv(input: &str, delimiter: Option<char>) -> CsvTable {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut truncated = input.len() > MAX_CSV_BYTES;
    let input = clip_utf8(input, MAX_CSV_BYTES);
    let delimiter = delimiter.unwrap_or_else(|| detect_delimiter(input));
    let mut rows = parse_rows(input, delimiter, &mut truncated);
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let columns = columns.min(MAX_CSV_COLS);
    let mut headers = if rows.is_empty() {
        Vec::new()
    } else {
        rows.remove(0)
    };
    headers.truncate(columns);
    headers.extend((headers.len() + 1..=columns).map(|number| format!("Column {number}")));
    for row in &mut rows {
        row.resize(columns, String::new());
    }
    CsvTable {
        delimiter,
        headers,
        rows,
        truncated,
    }
}

fn detect_delimiter(input: &str) -> char {
    let first = input.lines().find(|line| !line.trim().is_empty());
    let unquoted = || first.unwrap_or("").split('"').step_by(2);
    let count = |delimiter| unquoted().map(|part| part.matches(delimiter).count()).sum();
    let (tabs, commas): (usize, usize) = (count('\t'), count(','));
    if tabs > commas { '\t' } else { ',' }
}

fn parse_rows(input: &str, delimiter: char, truncated: &mut bool) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let (mut in_quotes, mut at_start) = (false, true);
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                in_quotes = chars.next_if_eq(&'"').is_some();
                if in_quotes {
                    field.push('"');
                }
            }
            _ if in_quotes => field.push(ch),
            '"' if at_start => (in_quotes, at_start) = (true, false),
            _ if ch == delimiter || matches!(ch, '\r' | '\n') => {
                at_start = true;
                let field = std::mem::take(&mut field);
                if row.len() < MAX_CSV_COLS {
                    row.push(field);
                } else {
                    *truncated = true;
                }
                if ch == delimiter {
                    continue;
                }
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                let row = std::mem::take(&mut row);
                let is_blank_end = row == [""] && chars.peek().is_none();
                if !is_blank_end {
                    rows.push(row);
                }
                if rows.len() > MAX_CSV_ROWS {
                    *truncated = true;
                    return rows;
                }
            }
            _ => {
                field.push(ch);
                at_start = false;
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        if row.len() < MAX_CSV_COLS {
            row.push(field);
        }
        rows.push(row);
    }
    rows
}

pub fn sort_and_filter_rows(table: &CsvTable, filter: &str, sort: Option<CsvSort>) -> Vec<usize> {
    let needle = filter.trim().to_ascii_lowercase();
    let has_needle = |cell: &String| cell.to_ascii_lowercase().contains(&needle);
    let mut shown: Vec<usize> = (0..table.rows.len())
        .filter(|&row| needle.is_empty() || table.rows[row].iter().any(has_needle))
        .collect();
    if let Some(CsvSort { col, dir }) = sort {
        let cell = |row: usize| table.rows[row].get(col).map_or("", String::as_str);
        shown.sort_by(|&a, &b| {
            let order = compare_cells(cell(a), cell(b)).then(a.cmp(&b));
            match dir {
                SortDirection::Asc => order,
                SortDirection::Desc => order.reverse(),
            }
        });
    }
    shown
}

pub(crate) fn compare_cells(a: &str, b: &str) -> Ordering {
    match (number_in(a), number_in(b)) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => {
            let (a, b) = (a.trim(), b.trim());
            a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
        }
    }
}

fn number_in(cell: &str) -> Option<f64> {
    let number = cell.trim().trim_start_matches(['$', '€', '£', '+']);
    let number = number.trim_end_matches('%').replace(',', "").parse();
    number.ok().filter(|number: &f64| number.is_finite())
}

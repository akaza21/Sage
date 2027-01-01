//! Markdown table width heuristic (`S-117`).

use gpui_component::text::TableData;

pub fn table_needs_horizontal_scroll(table: &TableData) -> bool {
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 || cols >= 4 {
        return cols >= 4;
    }
    let mut col_max: Vec<usize> = (0..cols)
        .map(|i| table.headers.get(i).map_or(0, |h| h.chars().count()))
        .collect();
    for row in &table.rows {
        for (i, cell) in row.iter().enumerate().take(cols) {
            col_max[i] = col_max[i].max(cell.chars().count());
        }
    }
    col_max
        .into_iter()
        .map(|c| {
            ((c as f32 * 7.6 + 24.0).max(80.0) / 2.0)
                .clamp(160.0, 420.0)
                .min((c as f32 * 7.6 + 24.0).max(80.0))
        })
        .sum::<f32>()
        > 480.0
}

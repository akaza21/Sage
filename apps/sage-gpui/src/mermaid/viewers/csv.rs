use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::*, px, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::super::highlight::{HScrollHeight, axis_locked_hscroll_box};
use super::ArtifactFile;
use super::csv_parse::{CsvSort, CsvTable, parse_csv, sort_and_filter_rows};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use crate::ui::words;

const COLUMN_W: f32 = 148.0;
const NUMBER_W: f32 = 44.0;
const ROW_H: f32 = 26.0;

struct CsvViewerState {
    sort: Option<CsvSort>,
    filter: Entity<InputState>,
    _typed: Subscription,
}

pub(super) struct CsvViewer(pub ArtifactFile);

impl RenderOnce for CsvViewer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (file, p) = (&self.0, self.0.palette);
        let id = &file.id;
        let viewer = SharedString::from(format!("csv-viewer-state-{id}"));
        let viewer = window.use_keyed_state(viewer, cx, |window, cx| {
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter rows…"));
            let typed = cx.subscribe_in(&filter, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    cx.notify();
                }
            });
            CsvViewerState {
                sort: None,
                filter,
                _typed: typed,
            }
        });
        let (sort, filter) = {
            let viewer = viewer.read(cx);
            (viewer.sort, viewer.filter.clone())
        };
        let needle = filter.read(cx).value();
        let delimiter = file.language.eq_ignore_ascii_case("tsv").then_some('\t');

        let mut hasher = DefaultHasher::new();
        (&file.text, delimiter).hash(&mut hasher);
        let table = SharedString::from(format!("{id}-csv-table-{}", hasher.finish()));
        let table =
            window.use_keyed_state(table, cx, |_, _| Arc::new(parse_csv(&file.text, delimiter)));
        let table = table.read(cx).clone();
        (&needle, sort).hash(&mut hasher);
        let rows = SharedString::from(format!("{id}-csv-shown-{}", hasher.finish()));
        let rows = window.use_keyed_state(rows, cx, |_, _| {
            Arc::new(sort_and_filter_rows(&table, &needle, sort))
        });
        let rows = rows.read(cx).clone();

        let (badge, extension) = match table.delimiter {
            '\t' => ("TSV", "tsv"),
            _ => ("CSV", "csv"),
        };
        let shown = match needle.trim() {
            "" => String::new(),
            _ => format!("{} / ", rows.len()),
        };
        let capped = if table.truncated { " (capped)" } else { "" };
        let (all, columns) = (table.rows.len(), table.headers.len());
        let facts = format!("{shown}{all} rows · {columns} cols{capped}");
        let exported = file.text.clone();
        let export = file.export_button("csv", extension, "CSV", move || {
            exported.as_bytes().to_vec()
        });
        let tools = h_flex()
            .gap(px(6.0))
            .child(
                div()
                    .w(px(150.0))
                    .child(Input::new(&filter).xsmall().cleanable(true)),
            )
            .child(file.copy_button("csv", "Copy table", file.text.clone(), "Copied CSV data"))
            .child(export.tooltip("Export CSV file"));
        file.card()
            .overflow_hidden()
            .child(file.header(badge, facts, tools))
            .child(render_table(id, table, rows, sort, viewer, p))
    }
}

fn render_table(
    id: &str,
    table: Arc<CsvTable>,
    rows: Arc<Vec<usize>>,
    sort: Option<CsvSort>,
    viewer: Entity<CsvViewerState>,
    p: SagePalette,
) -> AnyElement {
    if rows.is_empty() {
        return h_flex()
            .w_full()
            .h(px(96.0))
            .justify_center()
            .text_size(ui_px(12.0))
            .text_color(p.text_muted)
            .child("No matching rows.")
            .into_any_element();
    }
    let total_w = px((NUMBER_W + table.headers.len() as f32 * COLUMN_W).max(360.0));
    let number = move |text: SharedString| {
        words(10.5, p.text_dim, text)
            .w(px(NUMBER_W))
            .px(px(6.0))
            .flex_shrink_0()
            .text_right()
    };
    let headers = table.headers.iter().enumerate().map(|(column, name)| {
        let arrow = sort.filter(|sort| sort.col == column);
        let arrow = arrow.map_or("", |sort| sort.dir.arrow());
        let viewer = viewer.clone();
        h_flex()
            .id(SharedString::from(format!("{id}-col-{column}")))
            .w(px(COLUMN_W))
            .h_full()
            .px(px(8.0))
            .flex_shrink_0()
            .border_l_1()
            .border_color(p.hairline)
            .cursor_pointer()
            .hover(|h| h.bg(p.row_hover))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary)
            .on_click(move |_, _, cx| {
                viewer.update(cx, |viewer, cx| {
                    viewer.sort = CsvSort::after_click(viewer.sort, column);
                    cx.notify();
                });
            })
            .child(div().truncate().child(format!("{name}{arrow}")))
    });
    let head = h_flex()
        .w(total_w)
        .h(px(28.0))
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .child(number("#".into()))
        .children(headers);

    let body_h = (rows.len() as f32 * ROW_H + 12.0).clamp(100.0, 420.0);
    let list_id = SharedString::from(format!("{id}-csv-rows"));
    let list = uniform_list(list_id, rows.len(), move |range, _, _| {
        range
            .map(|shown| {
                let row = rows[shown];
                let cells = table.rows[row].iter().map(|cell| {
                    words(11.5, p.text_body, cell.clone())
                        .w(px(COLUMN_W))
                        .px(px(8.0))
                        .flex_shrink_0()
                        .truncate()
                        .border_l_1()
                        .border_color(p.hairline)
                });
                h_flex()
                    .w(total_w)
                    .h(px(ROW_H))
                    .border_b_1()
                    .border_color(p.hairline)
                    .when(shown % 2 == 1, |row| row.bg(p.subcard))
                    .child(number((row + 1).to_string().into()).font_family(MONO_FONT_FAMILY))
                    .children(cells)
            })
            .collect()
    })
    .size_full();
    axis_locked_hscroll_box(
        format!("{id}-csv-hscroll"),
        HScrollHeight::Auto,
        None,
        0.0,
        None,
        v_flex()
            .w(total_w)
            .child(head)
            .child(div().w(total_w).h(px(body_h)).child(list))
            .into_any_element(),
    )
}

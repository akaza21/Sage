use std::ops::Range;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, KeyDownEvent,
    ParentElement as _, ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::calendar::{Calendar, CalendarEvent, CalendarState, Date, Matcher};
use gpui_component::scroll::ScrollableElement as _;
use serde_json::{Value, json};

use super::cdp_input::{KeyInputSpec, dispatch_key};
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::worker::WorkerCommand;
use super::{BrowserPane, EngineSurface};
use crate::popover::{PopoverAnchor, popover_surface, render_popover_at};
use crate::theme::SagePalette;
use crate::ui::{MenuRow, first_click, menu_caption};

pub(super) const PICKER_ID: &str = "browser-page-picker";
const PICKER_JS: &str = include_str!("page_picker.js");
const ROW_HEIGHT: f32 = 24.0;
const LIST_HEIGHT: f32 = 312.0;
const LIST_WIDTHS: (f32, f32) = (140.0, 420.0);
const CALENDAR_WIDTH: f32 = 248.0;
const DAYS_OF_A_YEAR: usize = 366;

struct Row {
    label: String,
    option: Option<usize>,
    is_off: bool,
    is_selected: bool,
}

enum Choices {
    List {
        rows: Vec<Row>,
        at: usize,
    },
    Day {
        value: String,
        limits: [String; 2],
        kind: String,
    },
}

pub(super) struct PagePicker {
    rect: [f32; 4],
    choices: Choices,
    is_new: bool,
}

pub(super) struct PickerView {
    calendar: Entity<CalendarState>,
    scroll: UniformListScrollHandle,
    _day_chosen: Subscription,
}

impl PickerView {
    pub(super) fn new(window: &mut Window, cx: &mut Context<BrowserPane>) -> Self {
        let calendar = cx.new(|cx| CalendarState::new(window, cx));
        let _day_chosen = cx.subscribe(&calendar, |pane, _, event: &CalendarEvent, cx| {
            let CalendarEvent::Selected(day) = event;
            pane.choose_day(day, cx);
        });
        Self {
            calendar,
            scroll: UniformListScrollHandle::new(),
            _day_chosen,
        }
    }
}

impl PagePicker {
    fn parse(found: &Value) -> Option<Self> {
        let text = |value: &Value| {
            sage_acp_core::neutralized(value.as_str().unwrap_or_default(), true).into_owned()
        };
        let mut rect = [0.0; 4];
        for (side, value) in rect.iter_mut().zip(found["rect"].as_array()?) {
            *side = value.as_f64()? as f32;
        }
        let choices = if let Some(options) = found["options"].as_array() {
            let mut rows: Vec<Row> = Vec::new();
            let mut group = &Value::Null;
            for (index, option) in options.iter().enumerate() {
                if option["hidden"] == true {
                    continue;
                }
                if option["group"] != *group {
                    group = &option["group"];
                    rows.extend(group.is_string().then(|| Row {
                        label: text(group),
                        option: None,
                        is_off: true,
                        is_selected: false,
                    }));
                }
                rows.push(Row {
                    label: text(&option["label"]),
                    option: Some(index),
                    is_off: option["off"] == true,
                    is_selected: option["selected"] == true,
                });
            }
            let at = rows.iter().position(|row| row.is_selected).unwrap_or(0);
            (!rows.is_empty()).then_some(Choices::List { rows, at })?
        } else {
            Choices::Day {
                value: text(&found["value"]),
                limits: [text(&found["min"]), text(&found["max"])],
                kind: text(&found["type"]),
            }
        };
        Some(Self {
            rect,
            choices,
            is_new: true,
        })
    }
}
fn day_format(kind: &str) -> &'static str {
    match kind {
        "month" => "%Y-%m",
        "week" => "%G-W%V",
        _ => "%Y-%m-%d",
    }
}

fn field_value(kind: &str, day: &Date, before: &str) -> Option<String> {
    let day = day.format(day_format(kind))?;
    Some(if kind == "datetime-local" {
        let time = before.split_once('T').map_or("00:00", |(_, time)| time);
        format!("{day}T{time}")
    } else {
        day.to_string()
    })
}

fn days_of(kind: &str, value: &str) -> Date {
    let value = value.get(..10).unwrap_or(value);
    let new_year = value.get(..4).map(|year| format!("{year}-01-01"));
    let Date::Single(Some(new_year)) = Date::Single(new_year.and_then(|day| day.parse().ok()))
    else {
        return Date::Single(None);
    };
    let is_in = |day: &_| {
        Date::Single(Some(*day))
            .format(day_format(kind))
            .is_some_and(|day| day == value)
    };
    let mut days = std::iter::successors(Some(new_year), |day| day.tomorrow().ok())
        .take(DAYS_OF_A_YEAR)
        .skip_while(|day| !is_in(day))
        .take_while(is_in);
    let first = days.next();
    Date::Range(first, days.last().or(first))
}

impl ChromiumSession {
    pub(super) fn page(&self) -> (u64, Option<String>) {
        (
            self.audio.top_frame_nav_gen,
            self.audio.last_top_url.clone(),
        )
    }

    pub(super) fn read_page_picker(&mut self) -> Result<Option<PagePicker>, CdpError> {
        let found = self.eval_in_isolated_world(&format!("({PICKER_JS})('read')"), true)?;
        Ok(PagePicker::parse(&found))
    }
    pub(super) fn answer_page_picker(
        &mut self,
        chosen: Option<&Value>,
    ) -> Result<Option<FrameSnapshot>, CdpError> {
        let ask = if chosen.is_some() { "choose" } else { "close" };
        let call = format!("({PICKER_JS})('{ask}', {})", json!(chosen));
        if self.eval_in_isolated_world(&call, true)? != true {
            return super::cdp_input::finish_input(self, 40);
        }
        let escape = KeyInputSpec {
            key: "escape".to_owned(),
            text: None,
            modifiers: 0,
        };
        dispatch_key(self, &escape)
    }
}

impl BrowserPane {
    pub(super) fn show_page_picker(&mut self, read: Option<Option<PagePicker>>) {
        let Some(picker) = read else {
            return;
        };
        if let Some(Choices::List { at, .. }) = picker.as_ref().map(|picker| &picker.choices) {
            self.picker
                .scroll
                .scroll_to_item(*at, ScrollStrategy::Center);
        }
        self.page_picker = picker;
    }

    pub(super) fn close_page_picker(&mut self) -> bool {
        let was_open = self.page_picker.take().is_some();
        if was_open {
            self.send_worker(WorkerCommand::AnswerPicker(None));
        }
        was_open
    }
    pub(super) fn sync_picker_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.page_picker.as_mut().filter(|picker| picker.is_new) else {
            return;
        };
        picker.is_new = false;
        if let Choices::Day {
            value,
            limits,
            kind,
        } = &picker.choices
        {
            let [first, last] = [&limits[0], &limits[1]].map(|limit| days_of(kind, limit));
            let limits = Matcher::interval(first.start(), last.end());
            self.picker.calendar.update(cx, |calendar, cx| {
                *calendar = CalendarState::new(window, cx).disabled_matcher(limits);
                calendar.set_date(Date::Single(days_of(kind, value).start()), window, cx);
            });
        }
    }

    fn choose_day(&mut self, day: &Date, cx: &mut Context<Self>) {
        let Some(picker) = &self.page_picker else {
            return;
        };
        if let Choices::Day { value, kind, .. } = &picker.choices
            && let Some(value) = field_value(kind, day, value)
        {
            self.answer_page_picker(json!(value), cx);
        }
    }

    fn answer_page_picker(&mut self, chosen: Value, cx: &mut Context<Self>) {
        self.page_picker = None;
        self.send_worker(WorkerCommand::AnswerPicker(Some(chosen)));
        cx.notify();
    }

    fn choose_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(Choices::List { rows, .. }) = self.page_picker.as_ref().map(|open| &open.choices)
        else {
            return;
        };
        let row = rows.get(index).filter(|row| !row.is_off);
        if let Some(option) = row.and_then(|row| row.option) {
            self.answer_page_picker(json!(option), cx);
        }
    }
    pub(super) fn picker_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if event.keystroke.key == "escape" && self.close_page_picker() {
            cx.notify();
            return true;
        }
        let Some(Choices::List { rows, at }) =
            self.page_picker.as_mut().map(|open| &mut open.choices)
        else {
            return false;
        };
        let pressed = &event.keystroke;
        if pressed.modifiers.control || pressed.modifiers.platform {
            return false;
        }
        let can_pick = |index: &usize| !rows[*index].is_off;
        let after = *at + 1..rows.len();
        let next = match pressed.key.as_str() {
            "down" => after.clone().find(can_pick),
            "up" => (0..*at).rev().find(can_pick),
            "home" => (0..rows.len()).find(can_pick),
            "end" => (0..rows.len()).rev().find(can_pick),
            "enter" | "space" | "tab" => {
                let at = *at;
                self.choose_row(at, cx);
                return true;
            }
            _ => pressed.key_char.as_ref().and_then(|typed| {
                let typed = typed.to_lowercase();
                let starts = |index: &usize| rows[*index].label.to_lowercase().starts_with(&typed);
                after.clone().chain(0..*at).filter(can_pick).find(starts)
            }),
        };
        if let Some(next) = next {
            *at = next;
            self.picker
                .scroll
                .scroll_to_item(next, ScrollStrategy::Nearest);
            cx.notify();
        }
        true
    }
}

pub(super) fn render_page_picker(
    pane: &BrowserPane,
    p: SagePalette,
    window: &Window,
    cx: &mut Context<BrowserPane>,
) -> Option<AnyElement> {
    let picker = pane.page_picker.as_ref()?;
    let (EngineSurface::Live(frame), Some(page)) = (&pane.surface, pane.frame_bounds.get()) else {
        return None;
    };
    let scale = frame.draw_width / frame.viewport_width.max(1) as f32;
    let [x, y, width, height] = picker.rect.map(|side| side * scale);
    let (left, top) = (f32::from(page.left()) + x, f32::from(page.top()) + y);
    let at = PopoverAnchor::Button {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };
    let (card, width) = match &picker.choices {
        Choices::Day { .. } => (
            popover_surface(&p)
                .p_0()
                .child(Calendar::new(&pane.picker.calendar).border_0()),
            CALENDAR_WIDTH,
        ),
        Choices::List { rows, .. } => {
            let width = width.clamp(LIST_WIDTHS.0, LIST_WIDTHS.1);
            let height = (rows.len() as f32 * ROW_HEIGHT).min(LIST_HEIGHT);
            let rows = uniform_list(
                "browser-picker-rows",
                rows.len(),
                cx.processor(move |pane, range, _, cx| pane.picker_rows(range, &p, cx)),
            )
            .track_scroll(&pane.picker.scroll)
            .size_full();
            let list = div()
                .relative()
                .h(px(height))
                .child(rows)
                .vertical_scrollbar(&pane.picker.scroll);
            (
                popover_surface(&p).p(px(4.0)).w(px(width)).child(list),
                width,
            )
        }
    };
    let this = cx.weak_entity();
    let close = move |cx: &mut App| {
        let is_open = this.update(cx, |pane, _| pane.page_picker.is_some());
        let this = this.clone();
        cx.defer(move |cx| {
            let _ = this.update(cx, |pane, cx| {
                pane.close_page_picker();
                cx.notify();
            });
        });
        is_open.unwrap_or(false)
    };
    let card = card.into_any_element();
    Some(render_popover_at(
        PICKER_ID,
        at,
        (width, 2.0),
        card,
        close,
        window,
        cx,
    ))
}

impl BrowserPane {
    fn picker_rows(
        &self,
        range: Range<usize>,
        p: &SagePalette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(Choices::List { rows, at }) = self.page_picker.as_ref().map(|open| &open.choices)
        else {
            return Vec::new();
        };
        let shown = range.filter_map(|index| Some((index, rows.get(index)?)));
        shown
            .map(|(index, row)| {
                let Some(option) = row.option else {
                    return menu_caption(row.label.clone(), p)
                        .h(px(ROW_HEIGHT))
                        .into_any_element();
                };
                MenuRow::new(format!("browser-picker-{option}"), row.label.clone())
                    .checked(row.is_selected)
                    .disabled(row.is_off)
                    .build_compact(p)
                    .w_full()
                    .when(index == *at, |line| line.bg(p.row_pressed))
                    .on_click(first_click(
                        cx.listener(move |pane, _, _, cx| pane.choose_row(index, cx)),
                    ))
                    .into_any_element()
            })
            .collect()
    }
}

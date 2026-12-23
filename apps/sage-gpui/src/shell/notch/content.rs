use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Div, ElementId, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, canvas, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};

use super::shape::NotchRoom;
use super::{FADE_OUT, Layer, Mode, Notch};
use crate::platform::label;
use crate::state::{ANSWER_HOLD, ActiveOverlay};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, Status, icon_button};

const ROW_DELAY_MS: u64 = 90;
const ROW_STEP_MS: u64 = 20;
const ROW_FADE_MS: u64 = 180;
const REST_DELAY_MS: u64 = 200;
const REST_FADE_MS: u64 = 140;

fn fade_in(
    row: Div,
    id: impl Into<ElementId>,
    delay_ms: u64,
    fade_ms: u64,
    rise: f32,
) -> AnyElement {
    let total = Duration::from_millis(delay_ms + fade_ms);
    let start = delay_ms as f32 / (delay_ms + fade_ms) as f32;
    row.relative()
        .with_animation(id, Animation::new(total), move |row, time| {
            let linear = ((time - start) / (1.0 - start)).clamp(0.0, 1.0);
            let shown = 1.0 - (1.0 - linear).powi(2);
            row.opacity(shown).top(px(rise * (shown - 1.0)))
        })
        .into_any_element()
}

impl Notch {
    pub(super) fn render_leaving(
        &self,
        layer: &Layer,
        room: NotchRoom,
        width: f32,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = match layer.mode {
            Mode::Rest => room.rest(self.count()).width,
            _ => width.max(self.drawn.get().width),
        };
        self.place(
            width,
            self.render_rows(layer, room, width, palette, window, cx),
        )
        .with_animation(
            ("notch-leaving", layer.seq),
            Animation::new(FADE_OUT),
            |layer, time| layer.opacity(1.0 - time),
        )
        .into_any_element()
    }

    pub(super) fn render_current(
        &self,
        room: NotchRoom,
        width: f32,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layer = &self.layer;
        let (measured, seq) = (self.measured.clone(), layer.seq);
        let notch = cx.weak_entity();
        let measure = canvas(
            move |bounds, window, cx| {
                let content = (seq, f32::from(bounds.size.height));
                if measured.replace(content) != content {
                    window.defer(cx, move |_, cx| {
                        let _ = notch.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let is_rest = layer.mode == Mode::Rest;
        let (delay, fade, rise) = if is_rest {
            (REST_DELAY_MS, REST_FADE_MS, 0.0)
        } else {
            (ROW_DELAY_MS, ROW_FADE_MS, 6.0)
        };
        let rows = self
            .render_rows(layer, room, width, palette, window, cx)
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let delay = delay + ROW_STEP_MS * index.min(3) as u64;
                let id = ElementId::from(SharedString::from(format!("notch-row-{seq}-{index}")));
                fade_in(row, id, delay, fade, rise).into_any_element()
            });
        self.place(width, rows)
            .when(!is_rest, |layer| layer.child(measure))
            .into_any_element()
    }

    fn place(&self, width: f32, rows: impl IntoIterator<Item = impl IntoElement>) -> Div {
        div()
            .absolute()
            .top_0()
            .left(relative(0.5))
            .ml(px(1.0 - width / 2.0))
            .w(px(width - 2.0))
            .children(rows)
    }

    fn render_rows(
        &self,
        layer: &Layer,
        room: NotchRoom,
        width: f32,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let request = layer.request.as_ref().map(|(_, card)| card);
        match (layer.mode, request) {
            (Mode::Rest, _) => vec![self.render_rest(room, palette, cx)],
            (Mode::Search, _) => self.render_search(layer, width, palette, window, cx),
            (Mode::Answered, _) => vec![self.render_answered(palette, cx)],
            (Mode::Arrived, Some(card)) => vec![
                self.render_header(layer, card, width, palette, cx),
                self.render_arrived(layer.seq, card, width, palette, window, cx),
            ],
            (Mode::Open, Some(card)) => {
                let mut rows = vec![self.render_header(layer, card, width, palette, cx)];
                rows.extend(self.render_open(layer, card, palette, window, cx));
                rows
            }
            (Mode::Arrived | Mode::Open, None) => vec![
                h_flex()
                    .h(px(48.0))
                    .px(px(18.0))
                    .text_size(px(13.0))
                    .text_color(palette.text_secondary)
                    .child("Nothing needs you right now."),
            ],
        }
    }

    fn render_rest(&self, room: NotchRoom, palette: &SagePalette, cx: &mut Context<Self>) -> Div {
        let waiting = self.count();
        let (shortcut, opens) = if self.seen.is_editor {
            (label("Cmd+P", "Ctrl+P"), ActiveOverlay::QuickOpen)
        } else {
            (label("Cmd+K", "Ctrl+K"), ActiveOverlay::ChatSearch)
        };
        let text = self.seen.search_label.clone();
        let hover = palette.fill_soft;
        let only_icon = room.shows_only_icon();
        h_flex()
            .h(px(26.0))
            .child(
                h_flex()
                    .id("titlebar-command-center")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(8.0))
                    .px(px(if only_icon { 8.0 } else { 11.0 }))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .hover(move |search| search.bg(hover))
                    .labeled(format!("{text} ({shortcut})"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.overlay = Some(opens);
                            cx.notify();
                        });
                    }))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(14.0))
                            .text_color(palette.text_muted),
                    )
                    .when(!only_icon, |search| {
                        search.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.0))
                                .text_color(palette.text_primary)
                                .child(text),
                        )
                    })
                    .when(room.shows_shortcut(waiting), |search| {
                        search.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(shortcut),
                        )
                    }),
            )
            .when(waiting > 0, |rest| {
                let threads = if waiting == 1 {
                    "thread needs"
                } else {
                    "threads need"
                };
                let shortcut = label("Cmd+I", "Ctrl+I");
                rest.child(
                    h_flex()
                        .id("notch-count")
                        .debug_selector(|| "notch-count".into())
                        .h_full()
                        .flex_shrink_0()
                        .gap(px(4.0))
                        .px(px(if only_icon { 4.0 } else { 9.0 }))
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .hover(move |count| count.bg(hover))
                        .labeled(format!("{waiting} {threads} you ({shortcut})"))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_inbox(window, cx)))
                        .child(Status::NeedsInput.icon(palette).size(px(13.0)))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_medium()
                                .text_color(palette.warning)
                                .child(waiting.to_string()),
                        ),
                )
            })
    }

    fn render_answered(&self, palette: &SagePalette, cx: &mut Context<Self>) -> Div {
        let count = self.count();
        let next = text_button("notch-next", format!("Next ({count})"), palette)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_inbox(window, cx)));
        let time_left = div()
            .absolute()
            .left(px(22.0))
            .right(px(22.0))
            .bottom(px(-9.0))
            .h(px(2.0))
            .child(
                div()
                    .h_full()
                    .rounded(px(1.0))
                    .bg(palette.hairline_strong)
                    .with_animation(
                        ("notch-time-left", self.layer.seq),
                        Animation::new(ANSWER_HOLD).with_max_fps(10.0),
                        |bar, time| bar.w(relative(1.0 - time)),
                    ),
            );
        self.render_sent(palette, cx)
            .h(px(30.0))
            .mt(px(5.0))
            .mb(px(13.0))
            .pl(px(18.0))
            .pr(px(14.0))
            .when(count > 0, |row| row.child(next))
            .when(self.can_undo(), |row| row.child(time_left))
    }

    pub(super) fn render_sent(&self, palette: &SagePalette, cx: &mut Context<Self>) -> Div {
        let sent = self.sent.as_ref().map_or_else(String::new, |sent| {
            format!("{} sent to {}", sent.answer, sent.title)
        });
        h_flex()
            .gap(px(9.0))
            .text_size(px(13.0))
            .child(tick(false, palette))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.text_primary)
                    .child(sent),
            )
            .when(self.can_undo(), |row| {
                row.child(
                    text_button("notch-undo", "Undo", palette)
                        .debug_selector(|| "notch-undo".into())
                        .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx))),
                )
            })
    }
}

pub(super) fn tick(on_light: bool, palette: &SagePalette) -> Icon {
    let color = if on_light {
        palette.text_inverse
    } else {
        palette.success
    };
    Icon::new(IconName::Check)
        .size(px(14.0))
        .flex_shrink_0()
        .text_color(color)
}

pub(super) fn quiet_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    palette: &SagePalette,
) -> Stateful<Div> {
    let hover = palette.row_selected;
    icon_button(id, Icon::new(icon).size(px(14.0)), label)
        .text_color(palette.text_secondary)
        .hover(move |button| button.bg(hover))
}

pub(super) fn text_button(
    id: &'static str,
    text: impl Into<SharedString>,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (hover, text) = (palette.row_selected, text.into());
    h_flex()
        .id(id)
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
        .role(Role::Button)
        .aria_label(text.clone())
        .font_medium()
        .text_color(palette.text_primary)
        .child(text)
}

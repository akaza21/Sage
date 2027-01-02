use gpui::{
    Animation, AnimationExt as _, BoxShadow, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SpringAnimation, StatefulInteractiveElement as _, Styled as _,
    Window, black, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::Textarea;
use gpui_component::scroll::Scrollbar;
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use super::answers::Reading;
use super::content::{render_files, render_open_button, render_place};
use super::pull_requests::render_pull_requests;
use super::shown::Shown;
use super::{FADE_OUT, Peek, PeekEvent};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    ReadAsDisabled as _, SETTLE, icon_button, quiet_button, tinted_icon, words,
};

const WIDTH: f32 = 470.0;
const FULL_WIDTH_BELOW: f32 = 860.0;
const HEADER_HEIGHT: f32 = 44.0;
const FADE_IN_DELAY_MS: f32 = 50.0;
const FADE_IN_MS: f32 = 160.0;

impl Peek {
    fn render_layer(
        &self,
        shown: &Shown,
        reading: &Reading,
        text_height: f32,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Div {
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .h(px(HEADER_HEIGHT))
                    .flex_shrink_0()
                    .pl(px(20.0))
                    .pr(px(112.0))
                    .border_b_1()
                    .border_color(palette.hairline)
                    .text_size(ui_px(14.0))
                    .font_medium()
                    .text_color(palette.text_primary)
                    .child(div().min_w_0().truncate().child(shown.title.clone())),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("peek-body")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&reading.body)
                            .px(px(20.0))
                            .py(px(16.0))
                            .child(render_place(shown, palette))
                            .children(self.render_question(
                                shown,
                                reading,
                                text_height,
                                palette,
                                cx,
                            ))
                            .children(self.render_result(shown, palette, cx))
                            .children(render_pull_requests(shown, palette, cx))
                            .children(render_files(shown, palette, cx))
                            .child(render_open_button(palette, cx)),
                    )
                    .child(Scrollbar::vertical(&reading.body)),
            )
    }

    fn render_header_buttons(&self, palette: &SagePalette, cx: &Context<Self>) -> Div {
        let step = |id: &'static str, icon, label, forward: bool| {
            let enabled = self.can_step[usize::from(forward)];
            quiet_button(id, icon, label, palette)
                .debug_selector(move || id.to_owned())
                .when(!enabled, |button| {
                    button.text_color(palette.text_disabled).cursor_default()
                })
                .when(enabled, |button| {
                    button.on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(PeekEvent::Step { forward })),
                    )
                })
                .read_as_disabled(!enabled)
        };
        h_flex()
            .absolute()
            .top(px(8.0))
            .right(px(8.0))
            .gap(px(4.0))
            .child(step(
                "peek-previous",
                IconName::ChevronUp,
                "Previous thread",
                false,
            ))
            .child(step(
                "peek-next",
                IconName::ChevronDown,
                "Next thread",
                true,
            ))
            .child(
                quiet_button("peek-close", IconName::Close, "Close (Escape)", palette)
                    .debug_selector(|| "peek-close".to_owned())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PeekEvent::Close))),
            )
    }

    fn render_reply(&self, palette: &SagePalette, cx: &Context<Self>) -> Div {
        let (fill, arrow) = if self.reply.read(cx).value().trim().is_empty() {
            (palette.row_selected, palette.text_muted)
        } else {
            (palette.text_primary, palette.text_inverse)
        };
        v_flex()
            .flex_shrink_0()
            .px(px(16.0))
            .py(px(12.0))
            .gap(px(4.0))
            .child(
                h_flex()
                    .min_h(px(44.0))
                    .py(px(7.0))
                    .pl(px(6.0))
                    .pr(px(7.0))
                    .gap(px(8.0))
                    .items_end()
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .bg(palette.input_bg)
                    .child(
                        div()
                            .debug_selector(|| "peek-reply".to_owned())
                            .flex_1()
                            .min_w_0()
                            .child(Textarea::new(&self.reply).small().appearance(false).p_0()),
                    )
                    .child(
                        icon_button(
                            "peek-send",
                            tinted_icon(IconName::ArrowUp, 14.0, arrow),
                            "Send reply",
                        )
                        .debug_selector(|| "peek-send".to_owned())
                        .rounded_full()
                        .bg(fill)
                        .hover(move |button| button.bg(fill.opacity(0.88)))
                        .on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx))),
                    ),
            )
            .children(self.reply_note(cx).map(|note| {
                words(12.0, palette.text_muted, note)
                    .debug_selector(|| "peek-reply-note".to_owned())
                    .pl(px(14.0))
                    .truncate()
            }))
            .children(
                self.reply_error
                    .as_ref()
                    .map(|error| words(12.0, palette.danger, error.clone()).pl(px(14.0))),
            )
    }
}

pub(in crate::surface) fn width_beside_page(viewport: f32) -> Option<f32> {
    (viewport >= FULL_WIDTH_BELOW).then_some(WIDTH)
}

impl Render for Peek {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div().absolute().into_any_element();
        };
        let palette = self.state.read(cx).palette();
        let viewport = f32::from(window.viewport_size().width);
        let beside = width_beside_page(viewport);
        let fills = beside.is_none();
        let hidden = px(beside.unwrap_or(viewport) + 60.0);
        let text_height = f32::from(window.viewport_size().height) * 0.4;
        let moved = self.moved;
        let leaving = self.leaving.as_ref().map(|(shown, reading)| {
            self.render_layer(shown, reading, text_height, &palette, cx)
                .with_animation(
                    ("peek-leaving", self.seq),
                    Animation::new(FADE_OUT),
                    |layer, time| layer.opacity(1.0 - time),
                )
        });
        let total = FADE_IN_DELAY_MS + FADE_IN_MS;
        let current = self
            .render_layer(shown, &self.reading, text_height, &palette, cx)
            .relative()
            .with_animation(
                ("peek-thread", self.seq),
                Animation::new(std::time::Duration::from_millis(total as u64)),
                move |layer, time| {
                    if moved == 0.0 {
                        return layer;
                    }
                    let time = ((time * total - FADE_IN_DELAY_MS) / FADE_IN_MS).max(0.0);
                    let left = (1.0 - time).powi(2);
                    layer.opacity(1.0 - left).top(px(8.0 * moved * left))
                },
            );
        let shadow = black().opacity(if palette.is_dark { 0.4 } else { 0.12 });
        let layer = || div().absolute().inset_0();
        let spring = SpringAnimation::new(SETTLE)
            .to(if self.thread.is_some() {
                px(0.0)
            } else {
                hidden
            })
            .with_epsilon(0.1);
        v_flex()
            .id("peek")
            .debug_selector(|| "peek".to_owned())
            .absolute()
            .top_0()
            .bottom_0()
            .occlude()
            .on_click(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(PeekEvent::Used);
            }))
            .bg(palette.card)
            .shadow(vec![
                BoxShadow::new(px(-18.0), px(0.0), shadow).blur_radius(px(40.0)),
            ])
            .map(|panel| {
                if fills {
                    panel.w_full()
                } else {
                    panel
                        .w(px(WIDTH))
                        .border_l_1()
                        .border_color(palette.hairline_strong)
                }
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(leaving.map(|leaving| layer().child(leaving)))
                    .child(layer().occlude().child(current))
                    .child(self.render_header_buttons(&palette, cx)),
            )
            .child(self.render_reply(&palette, cx))
            .with_spring(
                "peek-slide",
                if self.slides {
                    spring.from(hidden)
                } else {
                    spring
                },
                |panel, away| panel.right(-away),
            )
            .into_any_element()
    }
}

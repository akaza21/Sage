use gpui::{
    AnimationExt as _, Bounds, Context, Corners, Entity, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent, ParentElement as _, Pixels, Role,
    SpringAnimation, StatefulInteractiveElement as _, Styled as _, Window, accesskit, canvas, div,
    fill, point, px, size,
};

use super::MessageMarks;
use crate::agent::chat_pane::format::format_relative_clock;
use crate::popover::{bounds_tracker, popover_surface};
use crate::shell::chat_search_text::clean_search_snippet_markdown;
use crate::theme::{SagePalette, active_conversation_width};
use crate::ui::{GROW_WIDTH, SETTLE};

const MIN_MESSAGES: usize = 2;
const LARGEST_SHARE_OF_VIEW: f32 = 0.6;
const PITCH: f32 = 9.0;
const SMALLEST_PITCH: f32 = 5.0;
const THICKNESS: f32 = 2.0;
const SPACE_AROUND: f32 = 8.0;
const COLUMN_PADDING: f32 = 16.0;
const NEIGHBORS_THAT_GROW: f32 = 2.2;
const CARD_WIDTH: f32 = 320.0;
const CARD_SPACE: f32 = 150.0;

#[derive(Clone, Copy)]
struct Widths {
    left: f32,
    area: f32,
    resting: f32,
    in_view: f32,
    reading: f32,
    pointed: f32,
}

impl Widths {
    fn beside_column(view_width: f32) -> Self {
        let column = f32::from(active_conversation_width()).min(view_width);
        let free = (view_width - column) / 2.0 + COLUMN_PADDING;
        if free >= 48.0 {
            Self {
                left: 12.0,
                area: 42.0,
                resting: 10.0,
                in_view: 14.0,
                reading: 18.0,
                pointed: 28.0,
            }
        } else {
            Self {
                left: 3.0,
                area: COLUMN_PADDING - 1.0,
                resting: 5.0,
                in_view: 7.0,
                reading: 9.0,
                pointed: 11.0,
            }
        }
    }
}

struct Strokes {
    widths: Widths,
    pitch: f32,
    in_view: Vec<bool>,
    resting: Hsla,
    shown: Hsla,
    strong: Hsla,
}

impl Strokes {
    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        (engaged, pointed, reading): (f32, f32, f32),
        window: &mut Window,
    ) {
        for (slot, is_in_view) in self.in_view.iter().enumerate() {
            let center = slot as f32 + 0.5;
            let near_pointer = (center - pointed) / NEIGHBORS_THAT_GROW;
            let growth = engaged * (-near_pointer * near_pointer).exp();
            let read = (1.0 - (center - reading).abs()).max(0.0);
            let widths = &self.widths;
            let (width, color) = if *is_in_view {
                (widths.in_view, self.shown)
            } else {
                (widths.resting, self.resting)
            };
            let width = width + (widths.reading - width) * read;
            let width = width + (widths.pointed - width).max(0.0) * growth;
            let color = color.blend(self.strong.opacity(read.max(growth * growth)));
            let y = center * self.pitch - THICKNESS / 2.0;
            let at = bounds.origin + point(px(0.0), px(y));
            let stroke = Bounds::new(at, size(px(width), px(THICKNESS)));
            window.paint_quad(fill(stroke, color).corner_radii(Corners::all(px(THICKNESS / 2.0))));
        }
    }
}

impl MessageMarks {
    fn message_at(&self, y: Pixels) -> Option<usize> {
        let area = self.rail_bounds.get()?;
        let height = f32::from(area.size.height) - 2.0 * SPACE_AROUND;
        let share = (f32::from(y - area.top()) - SPACE_AROUND) / height.max(1.0);
        let last = self.messages.len().checked_sub(1)?;
        Some(((share.max(0.0) * self.messages.len() as f32) as usize).min(last))
    }

    fn point_at(&mut self, pointed: Option<usize>, cx: &mut Context<Self>) {
        if self.pointed != pointed {
            self.visits += usize::from(self.pointed.is_none());
            self.pointed = pointed;
            cx.notify();
        }
    }

    fn go_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        let pane = self.pane.clone();
        cx.defer(move |cx| {
            let _ = pane.update(cx, |pane, cx| pane.go_to_message(ix, cx));
        });
    }

    fn step_to(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let last = self.messages.len().saturating_sub(1);
        let at = self.pointed.or(self.place.reading).unwrap_or(last);
        let to = match key {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        self.is_pointed_by_key = true;
        self.point_at(Some(to), cx);
        true
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let is_used = match key {
            "escape" if self.pointed.is_some() => {
                self.point_at(None, cx);
                true
            }
            _ => self.step_to(key, cx),
        };
        if is_used {
            cx.stop_propagation();
        }
    }

    pub(super) fn render_rail(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let state = self.state.read(cx);
        let (count, palette) = (self.messages.len(), state.palette());
        let view = self.place.view.map(f32::from);
        let tallest = view.height * LARGEST_SHARE_OF_VIEW;
        if !state.transcript_display.show_chat_outline
            || count < MIN_MESSAGES
            || tallest < SMALLEST_PITCH
        {
            return None;
        }
        let slots = count.min((tallest / SMALLEST_PITCH) as usize).max(1);
        let pitch = (tallest / slots as f32).min(PITCH);
        let height = pitch * slots as f32;
        let top = (view.height - height) / 2.0;
        let slot_of = move |ix: usize| ix * slots / count;
        let widths = Widths::beside_column(view.width);

        let has_focus = self.focus_handle.is_focused(window);
        let is_reached_by_key = has_focus && window.last_input_was_keyboard();
        let pointed = self
            .pointed
            .filter(|_| has_focus || !self.is_pointed_by_key);
        let pointed = pointed.or(self.place.reading.filter(|_| is_reached_by_key));
        let card_of = pointed.or(self.last_pointed).filter(|ix| *ix < count);
        self.last_pointed = card_of;
        let place_of = |ix: usize| slot_of(ix) as f32 + 0.5;
        let reading = self.place.reading.map_or(-2.0, place_of);
        let mut in_view = vec![false; slots];
        for ix in self.place.in_view.clone() {
            in_view[slot_of(ix.min(count - 1))] = true;
        }
        let strokes = Strokes {
            widths,
            pitch,
            in_view,
            resting: palette.text_disabled,
            shown: palette.text_muted,
            strong: palette.text_primary,
        };
        let pointed_at = card_of.map_or(reading, place_of);
        let spring = |config| SpringAnimation::new(config).with_epsilon(0.01);
        let card = card_of.and_then(|ix| self.render_card(ix, &palette, view.width, widths.area));
        let card_top = move |y: f32| {
            let lowest = (view.height - CARD_SPACE).max(0.0);
            (top + y * pitch - CARD_SPACE / 2.0).clamp(0.0, lowest)
        };
        let marks = move |engaged: f32, pointed: f32| {
            div()
                .absolute()
                .left(px(widths.left))
                .top(px(top))
                .w(px(widths.area))
                .h(px(height))
                .with_spring(
                    "read-mark",
                    spring(SETTLE).to(reading),
                    move |marks, read| {
                        marks.child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, (), window, _| {
                                    strokes.paint(bounds, (engaged, pointed, read), window)
                                },
                            )
                            .size_full(),
                        )
                    },
                )
        };
        let visit = self.visits;
        let drawn = div().absolute().inset_0().with_spring(
            "marks-in-use",
            spring(GROW_WIDTH).to(if pointed.is_some() { 1.0 } else { 0.0 }),
            move |drawn, engaged: f32| {
                drawn.child(div().absolute().inset_0().with_spring(
                    ("pointed-mark", visit),
                    spring(GROW_WIDTH).to(pointed_at),
                    move |drawn, pointed: f32| {
                        let card = card.filter(|_| engaged > 0.02).map(|card| {
                            div()
                                .absolute()
                                .left(px(widths.left + widths.area + 2.0))
                                .top(px(card_top(pointed)))
                                .h(px(CARD_SPACE))
                                .flex()
                                .items_center()
                                .opacity(engaged.min(1.0))
                                .child(card)
                        });
                        drawn.child(marks(engaged, pointed)).children(card)
                    },
                ))
            },
        );
        Some(
            div()
                .absolute()
                .inset_0()
                .child(drawn)
                .child(self.render_area(&palette, widths, top, height, pointed, cx)),
        )
    }

    fn render_area(
        &self,
        palette: &SagePalette,
        widths: Widths,
        top: f32,
        height: f32,
        pointed: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (slot_tag, count, accent) = (self.slot.tag(), self.messages.len(), palette.accent);
        let at = pointed.or(self.place.reading).unwrap_or_default();
        let text = self.messages.get(at).map_or("", |sent| sent.text.as_str());
        let value = format!("Message {} of {count}: {text}", at + 1);
        let step = |key: &'static str, marks: Entity<Self>| {
            move |_: Option<&accesskit::ActionData>, _: &mut Window, cx: &mut gpui::App| {
                marks.update(cx, |marks, cx| marks.step_to(key, cx));
            }
        };
        div()
            .id("message-marks")
            .debug_selector(move || format!("message-marks-{slot_tag}"))
            .absolute()
            .left(px(1.0))
            .top(px(top - SPACE_AROUND))
            .w(px(widths.left + widths.area - 1.0))
            .h(px(height + 2.0 * SPACE_AROUND))
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .track_focus(&self.focus_handle)
            .focus_visible(move |area| area.border_color(accent))
            .role(Role::Slider)
            .aria_label("Messages you sent")
            .aria_value(value)
            .aria_numeric_value((at + 1) as f64)
            .aria_min_numeric_value(1.0)
            .aria_max_numeric_value(count as f64)
            .on_a11y_action(accesskit::Action::Decrement, step("up", cx.entity()))
            .on_a11y_action(accesskit::Action::Increment, step("down", cx.entity()))
            .child(bounds_tracker(self.rail_bounds.clone()))
            .on_mouse_move(cx.listener(|marks, event: &MouseMoveEvent, _, cx| {
                marks.is_pointed_by_key = false;
                marks.point_at(marks.message_at(event.position.y), cx);
            }))
            .on_hover(cx.listener(|marks, is_over: &bool, _, cx| {
                if !is_over {
                    marks.point_at(None, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|marks, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                let to = if event.is_keyboard() {
                    marks.pointed.or(marks.place.reading)
                } else {
                    marks.message_at(event.position().y)
                };
                if let Some(ix) = to {
                    marks.go_to(ix, cx);
                }
            }))
            .on_key_down(cx.listener(|marks, event, _, cx| marks.on_key(event, cx)))
    }

    fn render_card(
        &self,
        ix: usize,
        palette: &SagePalette,
        view_width: f32,
        from: f32,
    ) -> Option<impl IntoElement + use<>> {
        let (message, slot_tag) = (self.messages.get(ix)?, self.slot.tag());
        let text = clean_search_snippet_markdown(&message.text);
        let mut about = format!("Message {} of {}", ix + 1, self.messages.len());
        let sent = format_relative_clock(message.sent_at);
        if !sent.is_empty() {
            about = format!("{about} · {sent}");
        }
        let width = CARD_WIDTH.min(view_width - from - 40.0).max(0.0);
        let card = popover_surface(palette)
            .debug_selector(move || format!("message-card-{slot_tag}"))
            .w(px(width))
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .line_height(px(19.0))
                    .text_color(palette.text_primary)
                    .line_clamp(4)
                    .text_ellipsis()
                    .child(text),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .child(about),
            );
        Some(card)
    }
}

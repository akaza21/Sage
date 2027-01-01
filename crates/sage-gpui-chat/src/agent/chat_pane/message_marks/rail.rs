use gpui::{
    AnimationExt as _, App, Bounds, Context, Corners, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseMoveEvent, ParentElement as _, Pixels, Role, SpringAnimation,
    StatefulInteractiveElement as _, Styled as _, Window, accesskit, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};

use super::MessageMarks;
use crate::agent::chat_pane::format::format_relative_clock;
use sage_gpui_core::popover::{bounds_tracker, popover_surface};
use sage_gpui_core::shell_shared::chat_search_text::clean_search_snippet_markdown;
use sage_gpui_core::theme::{SagePalette, active_conversation_width, ui_px};
use sage_gpui_core::ui::GROW_WIDTH;

const LARGEST_SHARE_OF_VIEW: f32 = 0.6;
const PITCH: f32 = 9.0;
const SMALLEST_PITCH: f32 = 5.0;
const THICKNESS: f32 = 2.0;
const SPACE_AROUND: f32 = 8.0;
const COLUMN_PADDING: f32 = 16.0;
const NEIGHBORS_THAT_GROW: f32 = 2.2;
const CARD_WIDTH: f32 = 320.0;
const CARD_SPACE: f32 = 150.0;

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

    fn on_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let last = self.messages.len().saturating_sub(1);
        let at = self.pointed.or(self.place.reading).unwrap_or(last);
        let to = match key {
            "up" => Some(at.saturating_sub(1)),
            "down" => Some((at + 1).min(last)),
            "home" => Some(0),
            "end" => Some(last),
            "escape" if self.pointed.is_some() => None,
            _ => return,
        };
        self.point_at(to, cx);
        cx.stop_propagation();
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
        let is_wanted = state.transcript_display.show_chat_outline;
        if !is_wanted || count < 2 || tallest < SMALLEST_PITCH {
            return None;
        }
        let slots = count.min((tallest / SMALLEST_PITCH) as usize);
        let pitch = (tallest / slots as f32).min(PITCH);
        let height = pitch * slots as f32;
        let top = (view.height - height) / 2.0;
        let slot_of = move |ix: usize| ix.min(count - 1) * slots / count;
        let column = f32::from(active_conversation_width()).min(view.width);
        let is_wide = (view.width - column) / 2.0 + COLUMN_PADDING >= 48.0;
        let [left, area, resting, shown, read, widest] = if is_wide {
            [12.0, 42.0, 10.0, 14.0, 18.0, 28.0]
        } else {
            [3.0, COLUMN_PADDING - 1.0, 5.0, 7.0, 9.0, 11.0]
        };

        let has_focus = self.focus_handle.is_focused(window);
        let is_over = |area: Bounds<Pixels>| area.contains(&window.mouse_position());
        let is_in_use = has_focus || self.rail_bounds.get().is_some_and(is_over);
        let by_key = has_focus && window.last_input_was_keyboard();
        let pointed = self.pointed.filter(|_| is_in_use);
        let pointed = pointed.or(self.place.reading.filter(|_| by_key));
        self.last_pointed = pointed.or(self.last_pointed).filter(|ix| *ix < count);

        let reading = self.place.reading.map(slot_of);
        let in_view = self.place.in_view.clone();
        let marks: Vec<_> = (0..slots)
            .map(|slot| {
                let is_shown = in_view.clone().any(|ix| slot_of(ix) == slot);
                match (reading == Some(slot), is_shown) {
                    (true, _) => (read, palette.text_primary),
                    (_, true) => (shown, palette.text_muted),
                    _ => (resting, palette.text_disabled),
                }
            })
            .collect();
        let paint =
            move |bounds: Bounds<Pixels>, engaged: f32, pointed: f32, window: &mut Window| {
                for (slot, (width, color)) in marks.iter().enumerate() {
                    let near_pointer = (slot as f32 - pointed) / NEIGHBORS_THAT_GROW;
                    let growth = engaged * (-near_pointer * near_pointer).exp();
                    let color = color.blend(palette.text_primary.opacity(growth * growth));
                    let width = width + (widest - width) * growth;
                    let y = (slot as f32 + 0.5) * pitch - THICKNESS / 2.0;
                    let at = bounds.origin + point(px(left), px(top + y));
                    let mark = fill(Bounds::new(at, size(px(width), px(THICKNESS))), color);
                    window.paint_quad(mark.corner_radii(Corners::all(px(THICKNESS / 2.0))));
                }
            };
        let card_left = left + area + 2.0;
        let card = self.last_pointed.map(|ix| {
            let width = CARD_WIDTH.min(view.width - area - 40.0).max(0.0);
            self.render_card(ix, width, &palette)
        });
        let card_top = move |pointed: f32| {
            let lowest = (view.height - CARD_SPACE).max(0.0);
            (top + (pointed + 0.5) * pitch - CARD_SPACE / 2.0).clamp(0.0, lowest)
        };
        let pointed_slot = self.last_pointed.map_or(0, slot_of) as f32;
        let spring = |to| SpringAnimation::new(GROW_WIDTH).to(to).with_epsilon(0.01);
        let visit = ("pointed-mark", self.visits);
        let layer = || div().absolute().inset_0();
        let drawn = layer().with_spring(
            "marks-in-use",
            spring(f32::from(u8::from(pointed.is_some()))),
            move |drawn, engaged: f32| {
                let card = card.filter(|_| engaged > 0.02).map(|card| {
                    let place = div()
                        .absolute()
                        .left(px(card_left))
                        .h(px(CARD_SPACE))
                        .flex();
                    place.items_center().opacity(engaged.min(1.0)).child(card)
                });
                drawn.child(layer().with_spring(
                    visit,
                    spring(pointed_slot),
                    move |drawn, at: f32| {
                        let marks = canvas(
                            |_, _, _| {},
                            move |bounds, (), window, _| paint(bounds, engaged, at, window),
                        );
                        drawn
                            .child(marks.size_full())
                            .children(card.map(|card| card.top(px(card_top(at)))))
                    },
                ))
            },
        );
        let area = self.render_area(&palette, pointed, cx);
        let area = area
            .top(px(top - SPACE_AROUND))
            .w(px(card_left - 3.0))
            .h(px(height + 2.0 * SPACE_AROUND));
        Some(layer().child(drawn).child(area))
    }

    fn render_area(
        &self,
        palette: &SagePalette,
        pointed: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (slot_tag, count, accent) = (self.slot.tag(), self.messages.len(), palette.accent);
        let at = pointed.or(self.place.reading).unwrap_or_default();
        let text = self.messages.get(at).map_or("", |sent| sent.text.as_str());
        let (marks, pane) = (cx.entity(), self.pane.clone());
        let step = |key: &'static str| {
            let marks = marks.clone();
            move |_: Option<&accesskit::ActionData>, _: &mut Window, cx: &mut App| {
                marks.update(cx, |marks, cx| marks.on_key(key, cx));
            }
        };
        div()
            .id("message-marks")
            .debug_selector(move || format!("message-marks-{slot_tag}"))
            .absolute()
            .left(px(1.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .track_focus(&self.focus_handle)
            .focus_visible(move |area| area.border_color(accent))
            .role(Role::Slider)
            .aria_label("Messages you sent")
            .aria_value(format!("Message {} of {count}: {text}", at + 1))
            .on_a11y_action(accesskit::Action::Decrement, step("up"))
            .on_a11y_action(accesskit::Action::Increment, step("down"))
            .child(bounds_tracker(self.rail_bounds.clone()))
            .on_mouse_move(cx.listener(|marks, event: &MouseMoveEvent, _, cx| {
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
            .on_click(move |event, _, cx| {
                cx.stop_propagation();
                let marks = marks.read(cx);
                let to = if event.is_keyboard() {
                    marks.pointed.or(marks.place.reading)
                } else {
                    marks.message_at(event.position().y)
                };
                if let Some(ix) = to {
                    let _ = pane.update(cx, |pane, cx| pane.go_to_message(ix, cx));
                }
            })
            .on_key_down(cx.listener(|marks, event: &KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.modified() {
                    marks.on_key(&event.keystroke.key, cx);
                }
            }))
    }

    fn render_card(&self, ix: usize, width: f32, palette: &SagePalette) -> gpui::Div {
        let (message, slot_tag) = (&self.messages[ix], self.slot.tag());
        let sent = format_relative_clock(message.sent_at);
        let about = format!("Message {} of {}", ix + 1, self.messages.len());
        let text = div().text_size(ui_px(13.0)).line_height(ui_px(19.0));
        let text = text.text_color(palette.text_primary).line_clamp(4);
        let text = text.child(clean_search_snippet_markdown(&message.text));
        let about = div()
            .child(about)
            .when(!sent.is_empty(), |about| about.child(format!(" · {sent}")));
        let about = about
            .flex()
            .text_size(ui_px(11.5))
            .text_color(palette.text_muted);
        popover_surface(palette)
            .debug_selector(move || format!("message-card-{slot_tag}"))
            .w(px(width))
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(6.0))
            .child(text.text_ellipsis())
            .child(about)
    }
}

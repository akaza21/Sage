use gpui::{
    AnimationExt as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, SpringAnimation, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};

use super::{MessageMarks, MessageStep};
use crate::shell::{GoToNewestMessage, GoToPreviousMessage, with_keys};
use crate::ui::{GROW_WIDTH, icon_button};

impl MessageMarks {
    pub(super) fn render_buttons(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let palette = self.state.read(cx).palette();
        let slot_tag = self.slot.tag();
        let is_shown = self.place.is_away_from_end;
        let button = |name: &str, icon, label: SharedString, step, is_enabled: bool| {
            let selector = format!("{name}-message-{slot_tag}");
            let id = SharedString::from(selector.clone());
            icon_button(id, Icon::new(icon).size(px(14.0)), label)
                .debug_selector(move || selector)
                .rounded_full()
                .text_color(palette.text_secondary)
                .map(|button: Stateful<_>| {
                    if is_enabled {
                        button
                            .hover(move |button| {
                                button
                                    .bg(palette.row_selected)
                                    .text_color(palette.text_primary)
                            })
                            .on_click(cx.listener(move |marks, _, _, cx| {
                                cx.stop_propagation();
                                marks.go(step, cx);
                            }))
                    } else {
                        button.text_color(palette.text_disabled).cursor_default()
                    }
                })
        };
        let previous = with_keys("Previous message", &GoToPreviousMessage, cx);
        let newest = with_keys("Newest message", &GoToNewestMessage, cx);
        let pill = h_flex()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded_full()
            .bg(palette.popover)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_md()
            .occlude()
            .child(button(
                "previous",
                IconName::ArrowUp,
                previous,
                MessageStep::Previous,
                self.previous().is_some(),
            ))
            .child(button(
                "newest",
                IconName::ArrowDown,
                newest,
                MessageStep::Newest,
                true,
            ));
        let buttons = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .justify_center();
        Some(
            buttons.with_spring(
                "message-buttons",
                SpringAnimation::new(GROW_WIDTH)
                    .to(if is_shown { 1.0 } else { 0.0 })
                    .with_epsilon(0.01),
                move |buttons, shown: f32| {
                    buttons.when(shown > 0.01, |buttons| {
                        let pill = pill.opacity(shown.min(1.0));
                        buttons.child(pill.mb(px(4.0 + 8.0 * shown)))
                    })
                },
            ),
        )
    }
}

use gpui::{
    AnimationExt as _, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    SpringAnimation, StatefulInteractiveElement as _, Styled as _, div, prelude::*, px,
};
use gpui_component::IconName;

use super::{GoToMessage, MessageMarks};
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::shell_shared::keybindings::with_keys;
use sage_gpui_core::ui::{GROW_WIDTH, quiet_button};

impl MessageMarks {
    pub(super) fn render_buttons(&self, cx: &App) -> impl IntoElement + use<> {
        let palette = self.state.read(cx).palette();
        let is_shown = self.place.is_away_from_end;
        let button = |name: &str, icon: IconName, label, to: GoToMessage| {
            let pane = self.pane.clone();
            let id = SharedString::from(format!("{name}-message-{}", self.slot.tag()));
            quiet_button(id.clone(), icon, with_keys(label, &to, cx), &palette)
                .debug_selector(move || id.to_string())
                .rounded_full()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = pane.update(cx, |pane, cx| pane.go_to(to, cx));
                })
        };
        let previous = GoToMessage::Previous;
        let previous = button("previous", IconName::ArrowUp, "Previous message", previous)
            .when(self.previous().is_none(), |button| button.opacity(0.4));
        let newest = GoToMessage::Newest;
        let newest = button("newest", IconName::ArrowDown, "Newest message", newest);
        let pill = popover_surface(&palette).flex_row().rounded_full();
        let pill = pill.p(px(2.0)).gap(px(2.0)).child(previous).child(newest);
        let place = div().absolute().right(px(16.0)).bottom_0();
        place
            .debug_selector(|| format!("message-jump-pill-{}", self.slot.tag()))
            .flex()
            .justify_end()
            .with_spring(
                "message-buttons",
                SpringAnimation::new(GROW_WIDTH)
                    .to(if is_shown { 1.0 } else { 0.0 })
                    .with_epsilon(0.01),
                move |place, shown: f32| {
                    place.when(shown > 0.01, |place| {
                        place.child(pill.opacity(shown.min(1.0)).mb(px(4.0 + 8.0 * shown)))
                    })
                },
            )
    }
}

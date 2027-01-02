//! Card layout and spring-positioned rendering for `WalkthroughOverlay`.

use gpui::{
    AnimationExt as _, AnyElement, Context, Div, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Role, SharedString, SpringAnimation,
    SpringPlayback, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::{h_flex, v_flex};
use sage_gpui_core::shell_shared::keybindings::DismissOverlay;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::SETTLE;
use sage_gpui_core::walkthrough::{
    ActiveWalkthrough, ContextualTip, WALKTHROUGH_CARD_WIDTH_PX, WALKTHROUGH_TIP_CARD_HEIGHT_PX,
    WALKTHROUGH_TOUR_CARD_HEIGHT_PX, WalkthroughPalette, WalkthroughPlacement, WalkthroughStop,
    compute_walkthrough_placement, walkthrough_anchor_bounds, walkthrough_spring_playback,
};

use super::WalkthroughOverlay;
use super::parts::{
    primary_action_btn, render_arrow, render_copy, render_spotlight_ring, render_spotlight_scrim,
    render_tip_header, render_tour_header, secondary_action_btn, text_action_btn,
};
use crate::shell::overlays::OverlayHost;

impl WalkthroughOverlay {
    pub(crate) fn render(
        &mut self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<OverlayHost>,
    ) -> Option<AnyElement> {
        let active = self.active?;
        if active.is_tour()
            && self.state.read(cx).overlay.is_none()
            && !self.contains_focused(window, cx)
        {
            window.focus(&self.primary_focus, cx);
        }
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width).max(320.0);
        let vh = f32::from(viewport.height).max(240.0);
        let vp_key = (vw.round() as i32, vh.round() as i32);
        let resized = self
            .last_viewport
            .replace(vp_key)
            .is_some_and(|p| p != vp_key);
        let playback =
            walkthrough_spring_playback(cx.reduce_motion() || self.snap_next_frame || resized);
        self.snap_next_frame = false;

        let reported = walkthrough_anchor_bounds(active.anchor(), cx);
        let est_h = if active.is_tour() {
            WALKTHROUGH_TOUR_CARD_HEIGHT_PX
        } else {
            WALKTHROUGH_TIP_CARD_HEIGHT_PX
        };
        let placement = compute_walkthrough_placement(
            active.anchor(),
            reported,
            (vw, vh),
            (WALKTHROUGH_CARD_WIDTH_PX, est_h),
        );
        if playback == SpringPlayback::Completed {
            self.drawn_spot.set(placement.spotlight);
            self.drawn_card
                .set((placement.card.left, placement.card.top));
        }
        let style = WalkthroughPalette::from_sage(&palette);

        let mut layer = div()
            .id("walkthrough-layer")
            .debug_selector(|| "walkthrough-layer".into())
            .absolute()
            .inset_0();

        if active.is_tour() {
            layer = layer.child(render_spotlight_scrim(placement.spotlight, (vw, vh), style));
            layer = layer.child(render_spotlight_ring(
                placement.spotlight,
                self.drawn_spot.clone(),
                style,
                playback,
            ));
        } else if !placement.used_fallback {
            layer = layer.child(render_spotlight_ring(
                placement.spotlight,
                self.drawn_spot.clone(),
                style,
                playback,
            ));
        }

        let card_shell = self.render_card(active, placement, style, cx);
        let (card_x_cell, card_y_cell) = (self.drawn_card.clone(), self.drawn_card.clone());
        let positioned_card = div()
            .id("walkthrough-card-pos")
            .absolute()
            .w(px(placement.card.width))
            .child(card_shell)
            .with_spring(
                "walkthrough-card-x",
                SpringAnimation::new(SETTLE)
                    .to(px(placement.card.left))
                    .with_epsilon(0.1)
                    .playback(playback),
                move |el, left| {
                    let (_, top) = card_x_cell.get();
                    card_x_cell.set((f32::from(left), top));
                    el.left(left).top(px(top))
                },
            )
            .with_spring(
                "walkthrough-card-y",
                SpringAnimation::new(SETTLE)
                    .to(px(placement.card.top))
                    .with_epsilon(0.1)
                    .playback(playback),
                move |el, top| {
                    let (left, _) = card_y_cell.get();
                    card_y_cell.set((left, f32::from(top)));
                    el
                },
            );

        Some(layer.child(positioned_card).into_any_element())
    }

    fn render_card(
        &self,
        active: ActiveWalkthrough,
        placement: WalkthroughPlacement,
        style: WalkthroughPalette,
        cx: &mut Context<OverlayHost>,
    ) -> AnyElement {
        let aria_label: SharedString = active.aria_label().into();
        let aria_desc: SharedString = active.body().into();
        let arrow = render_arrow(placement.arrow_side, placement.arrow_offset, style);

        let mut card = v_flex()
            .id("walkthrough-card")
            .debug_selector(|| "walkthrough-card".into())
            .relative()
            .w_full()
            .p(px(14.0))
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(style.card_bg)
            .border_1()
            .border_color(style.card_border)
            .shadow_lg()
            .occlude()
            .role(Role::Dialog)
            .aria_label(aria_label)
            .aria_description(aria_desc)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

        card = match active {
            ActiveWalkthrough::Tour(stop) => card
                .child(render_tour_header(stop, style))
                .child(render_copy(stop.title(), stop.body(), style))
                .child(self.render_tour_footer(stop, style, cx)),
            ActiveWalkthrough::Tip(tip) => card
                .child(render_tip_header(style))
                .child(render_copy(tip.title(), tip.body(), style))
                .child(self.render_tip_footer(tip, style, cx)),
        };

        let card_with_arrow = div()
            .relative()
            .w_full()
            .on_action(cx.listener(|host, _: &DismissOverlay, window, cx| {
                if host.walkthrough.dismiss_active(window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|host, ev: &KeyDownEvent, window, cx| {
                if host.walkthrough.handle_key_down(ev, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(card)
            .child(arrow);
        if active.is_tour() {
            card_with_arrow
                .focus_trap("walkthrough-focus", &self.card_focus)
                .into_any_element()
        } else {
            card_with_arrow
                .track_focus(&self.card_focus)
                .into_any_element()
        }
    }

    fn render_tour_footer(
        &self,
        stop: WalkthroughStop,
        style: WalkthroughPalette,
        cx: &mut Context<OverlayHost>,
    ) -> Div {
        let can_back = stop.prev().is_some();
        let is_last = stop.next().is_none();
        let next_label = if is_last { "Done" } else { "Next" };
        let next_aria = if is_last { "Finish tour" } else { "Next step" };

        let dots =
            h_flex()
                .items_center()
                .gap(px(4.0))
                .children(WalkthroughStop::ALL.into_iter().map(|item| {
                    let current = item == stop;
                    div()
                        .h(px(5.0))
                        .w(px(if current { 16.0 } else { 5.0 }))
                        .rounded_full()
                        .bg(if current {
                            style.dot_active
                        } else {
                            style.dot_inactive
                        })
                }));

        let skip_btn = text_action_btn(
            "walkthrough-skip",
            "Skip",
            "Skip tour",
            &self.skip_focus,
            style,
            cx.listener(|host, _, window, cx| {
                if host.walkthrough.complete_or_skip_tour(window, cx) {
                    cx.notify();
                }
            }),
        );

        let back_btn = secondary_action_btn(
            "walkthrough-back",
            "Back",
            "Previous step",
            !can_back,
            &self.back_focus,
            style,
            cx.listener(|host, _, window, cx| {
                if host.walkthrough.prev_step(window, cx) {
                    cx.notify();
                }
            }),
        );

        let next_btn = primary_action_btn(
            "walkthrough-next",
            next_label,
            next_aria,
            &self.primary_focus,
            style,
            cx.listener(|host, _, window, cx| {
                if host.walkthrough.activate_primary(window, cx) {
                    cx.notify();
                }
            }),
        );

        h_flex()
            .pt(px(2.0))
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(dots)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(skip_btn)
                    .child(back_btn)
                    .child(next_btn),
            )
    }

    fn render_tip_footer(
        &self,
        tip: ContextualTip,
        style: WalkthroughPalette,
        cx: &mut Context<OverlayHost>,
    ) -> Div {
        let dismiss_aria = format!("Dismiss tip: {}", tip.title());
        let primary = primary_action_btn(
            "walkthrough-tip-dismiss",
            tip.dismiss_label(),
            dismiss_aria,
            &self.primary_focus,
            style,
            cx.listener(|host, _, window, cx| {
                if host.walkthrough.dismiss_tip(window, cx) {
                    cx.notify();
                }
            }),
        );

        let secondary = tip.secondary_action_label().map(|label| {
            secondary_action_btn(
                "walkthrough-tip-action",
                label,
                label,
                false,
                &self.secondary_focus,
                style,
                cx.listener(|host, _, window, cx| {
                    if host.walkthrough.run_tip_secondary_action(window, cx) {
                        cx.notify();
                    }
                }),
            )
        });

        h_flex()
            .pt(px(2.0))
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .children(secondary)
            .child(primary)
    }
}

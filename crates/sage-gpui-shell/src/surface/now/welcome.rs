use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, BoxShadow, Context, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window,
    div, linear_color_stop, linear_gradient, px,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};

use super::{NowPage, page_title};
use sage_gpui_chat::agent::STARTER_PROMPTS;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::words;

pub(super) const ARRIVAL_HIGHLIGHT_DURATION: Duration = Duration::from_millis(1800);

pub(super) fn wrap_composer_arrival(
    composer: AnyElement,
    highlighted: bool,
    arrival_seq: u64,
    palette: &SagePalette,
    cx: &App,
) -> AnyElement {
    let tracker = sage_gpui_core::walkthrough::track_walkthrough_anchor(
        sage_gpui_core::walkthrough::WalkthroughAnchor::NewThread,
        cx,
    );
    if !highlighted {
        return div()
            .relative()
            .w_full()
            .child(composer)
            .children(tracker)
            .into_any_element();
    }
    let accent = palette.accent;
    let ring_surface = palette.accent_surface;
    let reduced = cx.reduce_motion();
    let frame = div()
        .debug_selector(|| "now-new-thread-highlight".to_owned())
        .relative()
        .w_full()
        .p(px(2.0))
        .rounded(px(26.0))
        .border_2()
        .border_color(accent)
        .bg(ring_surface.opacity(0.35))
        .shadow(vec![
            BoxShadow::new(px(0.0), px(0.0), accent.opacity(0.30)).blur_radius(px(14.0)),
        ])
        .child(composer)
        .children(tracker);
    if reduced {
        return frame.into_any_element();
    }
    frame
        .with_animation(
            ("now-new-thread-arrival-pulse", arrival_seq),
            Animation::new(ARRIVAL_HIGHLIGHT_DURATION),
            move |el, delta| {
                let pulse = (1.0 - delta).clamp(0.0, 1.0);
                let glow = 0.14 + 0.28 * pulse;
                let border_alpha = 0.55 + 0.45 * pulse;
                el.border_color(accent.opacity(border_alpha))
                    .bg(ring_surface.opacity(0.45 * pulse))
                    .shadow(vec![
                        BoxShadow::new(px(0.0), px(0.0), accent.opacity(glow))
                            .blur_radius(px(16.0)),
                    ])
            },
        )
        .into_any_element()
}

impl NowPage {
    pub(super) fn trigger_arrival_highlight(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.arrival_highlight = true;
        self.arrival_highlight_task = Some(cx.spawn_in(window, async move |page, cx| {
            cx.background_executor()
                .timer(ARRIVAL_HIGHLIGHT_DURATION)
                .await;
            let _ = page.update(cx, |page, cx| {
                page.arrival_highlight = false;
                page.arrival_highlight_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_dock(&self, palette: &SagePalette, cx: &App) -> impl IntoElement + use<> {
        let label_color = if self.arrival_highlight {
            palette.accent_text
        } else {
            palette.text_secondary
        };
        v_flex()
            .debug_selector(|| "now-new-thread-dock".to_owned())
            .relative()
            .flex_shrink_0()
            .w_full()
            .bg(palette.card)
            .pt(px(10.0))
            .child(
                div()
                    .debug_selector(|| "now-dock-fade".to_owned())
                    .absolute()
                    .top(px(-40.0))
                    .left_0()
                    .right_0()
                    .h(px(40.0))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(palette.card.opacity(0.0), 0.0),
                        linear_color_stop(palette.card, 1.0),
                    )),
            )
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(744.0))
                    .mx_auto()
                    .child(
                        words(12.5, label_color, "New thread")
                            .debug_selector(|| "now-new-thread-label".to_owned())
                            .px(px(24.0))
                            .mb(px(4.0))
                            .font_medium(),
                    )
                    .child(wrap_composer_arrival(
                        self.composer.clone().into_any_element(),
                        self.arrival_highlight,
                        self.last_arrival_seq,
                        palette,
                        cx,
                    )),
            )
    }

    pub(super) fn render_welcome(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (hover, focus) = (palette.row_hover, palette.accent);
        v_flex()
            .debug_selector(|| "now-welcome".to_owned())
            .size_full()
            .items_center()
            .justify_center()
            .pb(px(87.0))
            .child(
                page_title("What should we work on?", palette)
                    .line_height(ui_px(46.0))
                    .mb(px(12.0)),
            )
            .child(div().w_full().max_w(px(744.0)).child(wrap_composer_arrival(
                self.composer.clone().into_any_element(),
                self.arrival_highlight,
                self.last_arrival_seq,
                palette,
                cx,
            )))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .px(px(24.0))
                    .gap(px(8.0))
                    .children(STARTER_PROMPTS.map(|(label, prompt)| {
                        h_flex()
                            .id(label)
                            .role(Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .h(px(30.0))
                            .px(px(14.0))
                            .items_center()
                            .rounded(px(15.0))
                            .bg(palette.composer)
                            .border_1()
                            .border_color(palette.hairline_strong)
                            .text_size(ui_px(12.5))
                            .text_color(palette.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .focus_visible(move |s| s.border_color(focus))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                let chosen = page.state.read(cx).new_thread_project().is_some();
                                page.composer.update(cx, |composer, cx| {
                                    composer.set_draft(prompt, window, cx);
                                    if !chosen {
                                        composer.toggle_project_popover_from_hero(window, cx);
                                    }
                                });
                            }))
                            .child(label)
                    })),
            )
    }
}

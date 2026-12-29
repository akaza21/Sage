//! Local reactive widget input controls (`select`, `slider`, `toggle`, `search`) stored in
//! `WidgetLocalState` with zero LLM round-trip latency.

use gpui::{AnyElement, FontWeight, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::nodes::Painter;
use super::state::format_plain_number;
use crate::theme::{MONO_FONT_FAMILY, ui_px};
use crate::ui::{switch_track, tinted_icon, words};

impl Painter<'_> {
    pub(super) fn select_control(
        &self,
        bind_key: &str,
        label: Option<&str>,
        options: &[String],
        default: Option<&str>,
    ) -> AnyElement {
        let p = self.p;
        let first = options.first().map_or("", String::as_str);
        let state = self.local.read(self.cx);
        let current = state.select_val(bind_key, default, first).to_owned();
        let is_open = state.open_select.as_deref() == Some(bind_key);
        let toggle_key = bind_key.to_owned();
        let trigger = self
            .button(
                format!("widget-select-{bind_key}"),
                label.unwrap_or(bind_key).to_owned(),
                move |local| {
                    local.open_select = if local.open_select.as_deref() == Some(&toggle_key) {
                        None
                    } else {
                        Some(toggle_key.clone())
                    };
                },
            )
            .h(px(28.0))
            .px(px(10.0))
            .gap(px(6.0))
            .rounded(px(8.0))
            .bg(p.card)
            .border_1()
            .border_color(if is_open { p.accent } else { p.hairline_strong })
            .hover(move |d| d.bg(p.row_hover))
            .child(words(12.0, p.text_primary, current.clone()).font_weight(FontWeight::MEDIUM))
            .child(tinted_icon(IconName::ChevronDown, 12.0, p.text_muted));
        let row = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .children(label.map(|l| words(11.5, p.text_muted, l.to_owned())))
            .child(trigger);
        let menu = is_open.then(|| {
            let items = options.iter().enumerate().map(|(idx, opt)| {
                let active = *opt == current;
                let (k, val) = (bind_key.to_owned(), opt.clone());
                self.button(
                    format!("widget-select-opt-{bind_key}-{idx}"),
                    opt.clone(),
                    move |local| {
                        local.strings.insert(k.clone(), val.clone());
                        local.open_select = None;
                    },
                )
                .w_full()
                .justify_between()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .when(active, |d| d.bg(p.accent_surface))
                .when(!active, |d| d.hover(move |h| h.bg(p.row_hover)))
                .child(words(
                    12.0,
                    if active {
                        p.accent_text
                    } else {
                        p.text_primary
                    },
                    opt.clone(),
                ))
                .children(active.then(|| tinted_icon(IconName::Check, 12.0, p.accent)))
            });
            v_flex()
                .w_full()
                .max_w(px(260.0))
                .p(px(4.0))
                .gap(px(2.0))
                .rounded(px(8.0))
                .bg(p.popover)
                .border_1()
                .border_color(p.hairline_strong)
                .shadow_sm()
                .children(items)
        });
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(4.0))
            .child(row)
            .children(menu)
            .into_any_element()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "slider control mirrors the Slider WidgetNode variant fields"
    )]
    pub(super) fn slider_control(
        &self,
        bind_key: &str,
        label: &str,
        min: f64,
        max: f64,
        step: Option<f64>,
        default: Option<f64>,
        unit: Option<&str>,
    ) -> AnyElement {
        let p = self.p;
        let step = step.unwrap_or_else(|| ((max - min) / 10.0).max(0.01));
        let cur = self
            .local
            .read(self.cx)
            .slider_val(bind_key, min, max, default);
        let pct = ((cur - min) / (max - min).max(f64::EPSILON)).clamp(0.0, 1.0) as f32;
        let val_text = format!("{}{}", format_plain_number(cur), unit.unwrap_or(""));
        let (k_dec, k_inc) = (bind_key.to_owned(), bind_key.to_owned());
        let step_btn = |id: String, glyph: &'static str, next: f64, k: String| {
            self.button(id, format!("{label} {glyph}"), move |local| {
                local.numbers.insert(k.clone(), next.clamp(min, max));
            })
            .size(px(22.0))
            .justify_center()
            .rounded(px(5.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .hover(move |d| d.bg(p.row_hover))
            .text_size(ui_px(12.0))
            .text_color(p.text_primary)
            .child(glyph)
        };
        let dec = step_btn(
            format!("widget-slider-dec-{bind_key}"),
            "−",
            cur - step,
            k_dec,
        );
        let inc = step_btn(
            format!("widget-slider-inc-{bind_key}"),
            "+",
            cur + step,
            k_inc,
        );
        let stops = (0..=10).map(|i| {
            let v = min + (max - min) * (i as f64 / 10.0);
            let snapped = min + ((v - min) / step).round() * step;
            let k = bind_key.to_owned();
            let filled = (i as f32 / 10.0) <= pct + 0.01;
            self.button(
                format!("widget-slider-stop-{bind_key}-{i}"),
                format!("{label} {i}"),
                move |local| {
                    local.numbers.insert(k.clone(), snapped.clamp(min, max));
                },
            )
            .flex_1()
            .h(px(14.0))
            .items_center()
            .child(div().w_full().h(px(5.0)).rounded_full().bg(if filled {
                p.accent
            } else {
                p.fill_soft
            }))
        });
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(4.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap(px(8.0))
                    .child(words(11.5, p.text_muted, label.to_owned()).truncate())
                    .child(
                        words(11.5, p.accent_text, val_text)
                            .debug_selector({
                                let sel = format!("widget-slider-val-{bind_key}");
                                move || sel
                            })
                            .font_family(MONO_FONT_FAMILY)
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.0))
                    .child(dec)
                    .child(h_flex().flex_1().min_w_0().gap(px(2.0)).children(stops))
                    .child(inc),
            )
            .into_any_element()
    }

    pub(super) fn toggle_control(&self, bind_key: &str, label: &str, default: bool) -> AnyElement {
        let p = self.p;
        let on = self.local.read(self.cx).toggle_val(bind_key, default);
        let key = bind_key.to_owned();
        self.button(
            format!("widget-toggle-{bind_key}"),
            label.to_owned(),
            move |local| {
                let next = !local.toggle_val(&key, default);
                local.bools.insert(key.clone(), next);
            },
        )
        .h(px(28.0))
        .px(px(8.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline)
        .hover(move |d| d.bg(p.row_hover))
        .child(switch_track(format!("widget-toggle-sw-{bind_key}"), on, p))
        .child(words(12.0, p.text_primary, label.to_owned()))
        .into_any_element()
    }

    pub(super) fn search_control(&self, bind_key: &str) -> AnyElement {
        let Some((input, _)) = self.local.read(self.cx).search_inputs.get(bind_key) else {
            return div().into_any_element();
        };
        let sel = format!("widget-search-{bind_key}");
        div()
            .debug_selector(move || sel)
            .w_full()
            .min_w(px(140.0))
            .max_w(px(280.0))
            .child(Input::new(input).xsmall().cleanable(true))
            .into_any_element()
    }
}

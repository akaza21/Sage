//! Local reactive widget input controls (`select`, `slider`, `toggle`, `search`) stored in
//! `WidgetLocalState` with zero LLM round-trip latency.

use gpui::{AnyElement, App, Entity, FontWeight, Role, SharedString, Window, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::nodes::Painter;
use super::state::{WidgetLocalState, format_plain_number};
use sage_gpui_core::popover::{
    BoundsCell, PopoverDismissRegistry, anchor_from_button_bounds, bounds_tracker, closing,
    popover_menu_row_shell, popover_surface, render_popover_at,
};
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use sage_gpui_core::ui::{switch_track, tinted_icon, words};

#[derive(IntoElement)]
struct WidgetSelectControl {
    artifact_id: String,
    bind_key: String,
    label: Option<String>,
    options: Vec<String>,
    default: Option<String>,
    local: Entity<WidgetLocalState>,
    p: SagePalette,
}

impl RenderOnce for WidgetSelectControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.p;
        let first = self.options.first().map_or("", String::as_str);
        let (current, open_anchor) = {
            let state = self.local.read(cx);
            let cur = state
                .select_val(&self.bind_key, self.default.as_deref(), first)
                .to_owned();
            let anchor = state
                .open_select
                .as_ref()
                .filter(|(k, _)| k == &self.bind_key)
                .map(|(_, a)| *a);
            (cur, anchor)
        };
        let is_open = open_anchor.is_some();
        let pop_id = format!("widget-select-pop-{}-{}", self.artifact_id, self.bind_key);
        let bounds_key = SharedString::from(format!("wsb-{pop_id}"));
        let btn_bounds = window
            .use_keyed_state(bounds_key, cx, |_, _| BoundsCell::default())
            .read(cx)
            .clone();
        let trigger_id = format!("widget-select-{}", self.bind_key);
        let aria = self.label.clone().unwrap_or_else(|| self.bind_key.clone());
        let (local_click, key_click, pop_click, cell_click) = (
            self.local.clone(),
            self.bind_key.clone(),
            pop_id.clone(),
            btn_bounds.clone(),
        );
        let trigger = h_flex()
            .id(SharedString::from(trigger_id.clone()))
            .debug_selector(move || trigger_id)
            .role(Role::Button)
            .aria_label(SharedString::from(aria))
            .relative()
            .cursor_pointer()
            .h(px(28.0))
            .px(px(10.0))
            .gap(px(6.0))
            .rounded(px(8.0))
            .bg(p.card)
            .border_1()
            .border_color(if is_open { p.accent } else { p.hairline_strong })
            .hover(move |d| d.bg(p.row_hover))
            .on_click(move |ev, window, cx| {
                let open = local_click
                    .read(cx)
                    .open_select
                    .as_ref()
                    .is_some_and(|(k, _)| k == &key_click);
                if PopoverDismissRegistry::should_open_on_toggle(&pop_click, open, window, cx) {
                    let anchor = anchor_from_button_bounds(&cell_click, ev.position());
                    local_click.update(cx, |st, cx| {
                        st.open_select = Some((key_click.clone(), anchor));
                        cx.notify();
                    });
                } else {
                    local_click.update(cx, |st, cx| {
                        st.open_select = None;
                        cx.notify();
                    });
                }
            })
            .child(bounds_tracker(btn_bounds))
            .child(words(12.0, p.text_primary, current.clone()).font_weight(FontWeight::MEDIUM))
            .child(tinted_icon(IconName::ChevronDown, 12.0, p.text_muted));

        let menu = open_anchor.map(|anchor| {
            let items = self.options.iter().enumerate().map(|(idx, opt)| {
                let active = *opt == current;
                let (local_opt, key_opt, val_opt, pop_opt) = (
                    self.local.clone(),
                    self.bind_key.clone(),
                    opt.clone(),
                    pop_id.clone(),
                );
                let opt_id = format!("widget-select-opt-{}-{idx}", self.bind_key);
                popover_menu_row_shell(SharedString::from(opt_id.clone()), &p)
                    .debug_selector(move || opt_id)
                    .role(Role::Button)
                    .aria_label(SharedString::from(opt.clone()))
                    .w_full()
                    .h(px(28.0))
                    .justify_between()
                    .when(active, |d| d.bg(p.accent_surface))
                    .on_click(move |_, _, cx| {
                        PopoverDismissRegistry::unregister(&pop_opt, cx);
                        local_opt.update(cx, |st, cx| {
                            st.strings.insert(key_opt.clone(), val_opt.clone());
                            st.open_select = None;
                            cx.notify();
                        });
                    })
                    .child(
                        words(
                            12.0,
                            if active {
                                p.accent_text
                            } else {
                                p.text_primary
                            },
                            opt.clone(),
                        )
                        .truncate(),
                    )
                    .children(active.then(|| tinted_icon(IconName::Check, 12.0, p.accent)))
            });
            let card = popover_surface(&p)
                .w(px(220.0))
                .p(px(4.0))
                .child(
                    v_flex()
                        .id(SharedString::from(format!("{pop_id}-list")))
                        .w_full()
                        .max_h(px(240.0))
                        .gap(px(2.0))
                        .overflow_y_scrollbar()
                        .children(items),
                )
                .into_any_element();
            render_popover_at(
                pop_id,
                anchor,
                (220.0, 4.0),
                card,
                closing(&self.local, |st| st.open_select.take().is_some()),
                window,
                cx,
            )
        });

        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .children(self.label.map(|l| words(11.5, p.text_muted, l)))
            .child(trigger)
            .children(menu)
    }
}

impl Painter<'_> {
    pub(super) fn select_control(
        &self,
        bind_key: &str,
        label: Option<&str>,
        options: &[String],
        default: Option<&str>,
    ) -> AnyElement {
        WidgetSelectControl {
            artifact_id: self.artifact_id.to_owned(),
            bind_key: bind_key.to_owned(),
            label: label.map(str::to_owned),
            options: options.to_vec(),
            default: default.map(str::to_owned),
            local: self.local.clone(),
            p: self.p,
        }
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

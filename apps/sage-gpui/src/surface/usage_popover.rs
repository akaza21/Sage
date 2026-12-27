use gpui::{
    AnyElement, App, Div, Entity, FontWeight, Hsla, MouseButton, SharedString, Stateful, div,
    prelude::*, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_service::QuotaProbeTrigger;
use sage_ui_model::HarnessMark;

use super::provider_usage::{ProviderUsage, UsageLimit};
use crate::agent::brand_color;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, harness_mark_tinted, ui_px};
use crate::ui::{KeyboardStop as _, words};

pub(crate) const USAGE_CARD_W: f32 = 388.0;
pub(super) const LOW_QUOTA_PCT: u8 = 20;

pub(super) fn render_usage_popover(
    usage: &ProviderUsage,
    state: &Entity<WorkbenchState>,
    close: impl Fn(&mut App) -> bool + Clone + 'static,
    palette: SagePalette,
) -> AnyElement {
    let color = brand_color(Some(usage.brand), &palette);
    let mark = harness_mark_tinted(&HarnessMark::Brand(usage.brand), 14.0, color, &palette);
    let trigger = usage
        .harness_id
        .clone()
        .map_or(QuotaProbeTrigger::ManualRefresh, |harness_id| {
            QuotaProbeTrigger::OnDemand { harness_id }
        });
    let (probed, close_card) = (state.clone(), close.clone());
    let refresh = Icon::new(AssetIcon::RefreshCw).size(px(11.5));
    let header = h_flex()
        .h(px(22.0))
        .gap(px(7.0))
        .child(mark)
        .child(words(12.5, palette.text_primary, usage.name).font_weight(FontWeight::SEMIBOLD))
        .children(usage.plan.clone().map(|plan| {
            words(10.0, palette.text_muted, plan)
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(palette.fill_soft)
        }))
        .child(div().flex_1())
        .child(
            header_button("usage-refresh", "Refresh usage", refresh, palette).on_click(
                move |_, _, cx| {
                    let runtime = &probed.read(cx).runtime;
                    runtime.spawn_quota_probe_with_trigger(trigger.clone());
                },
            ),
        )
        .child(
            header_button(
                "usage-close",
                "Close",
                Icon::new(IconName::Close).size(px(12.0)),
                palette,
            )
            .on_click(move |_, _, cx| _ = close_card(cx)),
        );
    let card = v_flex()
        .id(SharedString::from(format!("usage-pop-{}", usage.name)))
        .w(px(USAGE_CARD_W))
        .rounded(px(11.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .p(px(12.0))
        .gap(px(6.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header);
    if !usage.limits.is_empty() {
        return card.child(render_limits(usage, palette)).into_any_element();
    }
    let sign_in = usage.harness_id.clone().filter(|_| usage.can_sign_in);
    let sign_in = sign_in.map(|harness_id| {
        let (state, close) = (state.clone(), close.clone());
        let on_accent = SagePalette {
            accent: palette.text_inverse,
            ..palette
        };
        text_button("Sign in", palette.text_inverse, &on_accent)
            .bg(palette.accent)
            .hover(move |button| button.bg(palette.accent_hover))
            .on_click(move |_, _, cx| {
                close(cx);
                state.update(cx, |state, cx| {
                    state.start_harness_sign_in_async(harness_id.clone(), cx);
                });
            })
    });
    let state = state.clone();
    let settings = text_button("Settings", palette.text_secondary, &palette)
        .bg(palette.fill_soft)
        .hover(move |button| button.bg(palette.fill_active))
        .on_click(move |_, _, cx| {
            close(cx);
            state.update(cx, |state, cx| {
                state.open_settings_section(SettingsSection::Harnesses, cx);
            });
        });
    card.child(words(11.5, palette.text_muted, usage.hint.clone()).whitespace_normal())
        .child(
            h_flex()
                .pt(px(2.0))
                .gap(px(6.0))
                .justify_end()
                .children(sign_in)
                .child(settings),
        )
        .into_any_element()
}

fn header_button(
    id: &'static str,
    label: &'static str,
    icon: Icon,
    palette: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .button_stop(label, &palette)
        .size(px(22.0))
        .rounded(px(6.0))
        .justify_center()
        .cursor_pointer()
        .hover(move |button| button.bg(palette.row_hover))
        .child(icon.text_color(palette.text_muted))
}

fn text_button(label: &'static str, color: Hsla, palette: &SagePalette) -> Stateful<Div> {
    words(11.0, color, label)
        .id(label)
        .button_stop(label, palette)
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .cursor_pointer()
}

fn render_limits(usage: &ProviderUsage, palette: SagePalette) -> Div {
    let label_widths = usage.limits.iter().map(|limit| limit.label.chars().count());
    let label_width = px(match label_widths.max() {
        Some(13..) => 124.0,
        Some(8..) => 88.0,
        _ => 64.0,
    });
    let limits = usage.limits.iter();
    v_flex()
        .w_full()
        .gap(px(4.0))
        .children(limits.map(|limit| render_limit(limit, label_width, palette)))
        .children(usage.credits.map(|credits| {
            h_flex()
                .pt(px(2.0))
                .border_t_1()
                .border_color(palette.hairline)
                .justify_between()
                .child(words(11.0, palette.text_muted, "Credits"))
                .child(words(
                    11.0,
                    palette.text_secondary,
                    format!("{credits:.0} left"),
                ))
        }))
        .children(
            usage
                .stale_age
                .clone()
                .map(|age| words(10.5, palette.text_dim, age).pt(px(1.0))),
        )
}

fn render_limit(limit: &UsageLimit, label_width: gpui::Pixels, palette: SagePalette) -> Div {
    let (text, bar) = match (limit.left <= LOW_QUOTA_PCT, palette.is_dark) {
        (true, _) => (palette.warning, palette.warning),
        (false, true) => (palette.text_primary, palette.text_primary),
        (false, false) => (palette.text_primary, palette.text_body),
    };
    let (reset, reset_color) = match limit.resets_in.clone() {
        Some(reset) => (reset, palette.text_dim),
        None => ("—".to_owned(), palette.text_disabled),
    };
    let column = |width: f32, size: f32, color: Hsla, text: String| {
        h_flex()
            .w(px(width))
            .flex_shrink_0()
            .justify_end()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_right()
            .font_family(MONO_FONT_FAMILY)
            .text_size(ui_px(size))
            .text_color(color)
            .child(text)
    };
    let left = column(68.0, 11.5, text, format!("{}% left", limit.left));
    let filled = relative(f32::from(limit.left) / 100.0);
    h_flex()
        .w_full()
        .h(px(22.0))
        .gap(px(8.0))
        .child(
            words(12.0, palette.text_muted, limit.label.clone())
                .w(label_width)
                .flex_shrink_0()
                .truncate(),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(64.0))
                .h(px(4.0))
                .rounded_full()
                .bg(palette.hairline_strong)
                .overflow_hidden()
                .child(div().h_full().w(filled).rounded_full().bg(bar)),
        )
        .child(left.font_weight(FontWeight::SEMIBOLD))
        .child(column(60.0, 11.0, reset_color, reset))
}

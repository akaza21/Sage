//! Data display & interactive control renderers (`kpi`, `progress`, `badge`, `text`, `checklist`,
//! `action_button`).

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::*, px,
    relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::{ActionVariant, ChecklistItem, TextStyle, WidgetTone};

use super::state::{WidgetLocalState, stage_widget_action_prompt, tone_color, tone_surface};
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

pub(super) fn render_kpi(
    label: &str,
    value: &str,
    delta: Option<&str>,
    tone: WidgetTone,
    p: &SagePalette,
) -> AnyElement {
    let accent = tone_color(tone, p);
    let surface = tone_surface(tone, p);
    v_flex()
        .w_full()
        .min_w_0()
        .p(px(10.0))
        .gap(px(4.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .truncate()
                .child(label.to_owned()),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_baseline()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(20.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(value.to_owned()),
                )
                .when_some(delta, |d, dt| {
                    d.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(99.0))
                            .bg(surface)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent)
                            .child(dt.to_owned()),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn render_progress(
    label: &str,
    value: f32,
    tone: WidgetTone,
    detail: Option<&str>,
    p: &SagePalette,
) -> AnyElement {
    let clamped = value.clamp(0.0, 1.0);
    let pct = (clamped * 100.0).round() as u32;
    let bar_color = match tone {
        WidgetTone::Neutral => p.accent,
        other => tone_color(other, p),
    };
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(4.0))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(label.to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_family(MONO_FONT_FAMILY)
                        .text_color(p.text_secondary)
                        .child(detail.map_or_else(|| format!("{pct}%"), str::to_owned)),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(7.0))
                .rounded_full()
                .bg(p.fill_soft)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(clamped))
                        .rounded_full()
                        .bg(bar_color),
                ),
        )
        .into_any_element()
}

pub(super) fn render_badge(label: &str, tone: WidgetTone, p: &SagePalette) -> AnyElement {
    let fg = tone_color(tone, p);
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(tone_surface(tone, p))
        .border_1()
        .border_color(fg.opacity(0.30))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.to_owned())
        .into_any_element()
}

pub(super) fn render_text(content: &str, style: TextStyle, p: &SagePalette) -> AnyElement {
    match style {
        TextStyle::Heading => div()
            .w_full()
            .min_w_0()
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary)
            .child(content.to_owned())
            .into_any_element(),
        TextStyle::Body => div()
            .w_full()
            .min_w_0()
            .text_size(px(13.0))
            .text_color(p.text_body)
            .child(content.to_owned())
            .into_any_element(),
        TextStyle::Muted => div()
            .w_full()
            .min_w_0()
            .text_size(px(12.0))
            .text_color(p.text_muted)
            .child(content.to_owned())
            .into_any_element(),
        TextStyle::Mono => div()
            .w_full()
            .min_w_0()
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .font_family(MONO_FONT_FAMILY)
            .text_size(px(12.0))
            .text_color(p.text_primary)
            .child(content.to_owned())
            .into_any_element(),
    }
}

pub(super) fn render_checklist(
    title: Option<&str>,
    items: &[ChecklistItem],
    path: &str,
    local: &Entity<WidgetLocalState>,
    p: &SagePalette,
    cx: &App,
) -> AnyElement {
    let st = local.read(cx);
    let done = items
        .iter()
        .filter(|it| st.is_checked(&format!("{path}:{}", it.id), it.checked))
        .count();
    let total = items.len();
    let hover_bg = p.row_hover;

    let mut list = v_flex()
        .w_full()
        .min_w_0()
        .p(px(10.0))
        .gap(px(6.0))
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .truncate()
                        .child(title.unwrap_or("Checklist").to_owned()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("widget-chk-count-{done}-of-{total}"))
                        .text_size(px(11.0))
                        .font_family(MONO_FONT_FAMILY)
                        .text_color(p.text_muted)
                        .child(format!("{done}/{total}")),
                ),
        );

    for item in items {
        let key = format!("{path}:{}", item.id);
        let checked = st.is_checked(&key, item.checked);
        let default_checked = item.checked;
        let local_handle = local.clone();
        let row_id = format!("widget-chk-{path}-{}", item.id);
        let dbg = row_id.clone();
        let label = item.label.clone();
        let note = item.note.clone();
        let check_box = div()
            .size(px(15.0))
            .flex_shrink_0()
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(if checked { p.accent } else { p.hairline_strong })
            .bg(if checked { p.accent } else { p.card })
            .when(checked, |d| {
                d.child(
                    Icon::new(IconName::Check)
                        .size(px(10.0))
                        .text_color(p.text_inverse),
                )
            });

        list = list.child(
            h_flex()
                .id(SharedString::from(row_id))
                .debug_selector(move || dbg.clone())
                .role(Role::Button)
                .aria_label(SharedString::from(format!(
                    "{}: {}",
                    if checked { "Uncheck" } else { "Check" },
                    label
                )))
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(8.0))
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |h| h.bg(hover_bg))
                .on_click(move |_, _, cx| {
                    local_handle.update(cx, |s, cx| {
                        s.toggle_checked(key.clone(), default_checked);
                        cx.notify();
                    });
                })
                .child(div().pt(px(2.0)).child(check_box))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(if checked {
                                    p.text_muted
                                } else {
                                    p.text_primary
                                })
                                .when(checked, |d| d.line_through())
                                .child(label),
                        )
                        .when_some(note, |d, n| {
                            d.child(div().text_size(px(11.0)).text_color(p.text_muted).child(n))
                        }),
                ),
        );
    }
    list.into_any_element()
}

pub(super) fn render_action_button(
    label: &str,
    variant: ActionVariant,
    prompt: &str,
    path: &str,
    state: &Entity<WorkbenchState>,
) -> AnyElement {
    let wb = state.clone();
    let prompt_owned = prompt.to_owned();
    let id = format!("widget-action-{path}");
    let dbg = id.clone();
    let mut btn = Button::new(SharedString::from(id))
        .small()
        .label(label.to_owned())
        .tooltip("Stage prompt in active chat composer")
        .on_click(move |_, _, cx| {
            stage_widget_action_prompt(&wb, &prompt_owned, cx);
        });
    btn = match variant {
        ActionVariant::Primary => btn.primary(),
        ActionVariant::Secondary => btn.outline(),
        ActionVariant::Ghost => btn.ghost(),
    };
    div()
        .debug_selector(move || dbg.clone())
        .child(btn)
        .into_any_element()
}

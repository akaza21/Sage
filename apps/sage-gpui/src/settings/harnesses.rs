//! Harnesses section for `SettingsView`: curated list, default harness & derived models.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::SettingsView;
use super::harness_card::{brand_dot_color, render_harness_card};
use super::ui::{action_button, divider, section_header, status_badge, subcard};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) fn render_harnesses(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (harnesses, selected_harness_id, selected_model_id) = {
        let s = view.state.read(cx);
        (
            s.harnesses.clone(),
            s.selected_harness_id.clone(),
            s.selected_model_id.clone(),
        )
    };
    let mono = cx.theme().mono_font_family.clone();

    v_flex()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Harnesses",
                    "Curated ACP CLI harnesses discovered out-of-process and derived models.",
                    palette,
                ))
                .child(action_button(
                    "rediscover-harnesses",
                    "Rediscover harnesses",
                    IconName::RefreshCw,
                    false,
                    palette,
                    cx.listener(|this, _, _, cx| this.rediscover_harnesses(cx)),
                )),
        )
        .when(harnesses.is_empty(), |this| {
            this.child(
                subcard(palette).child(
                    div()
                        .text_sm()
                        .text_color(palette.text_muted)
                        .child("No harnesses registered yet. Click Rediscover harnesses to probe."),
                ),
            )
        })
        .when(!harnesses.is_empty(), |this| {
            let selection = SelectionView {
                harnesses: &harnesses,
                selected_harness_id: selected_harness_id.as_deref(),
                models: &view.harness_models,
                selected_model_id: selected_model_id.as_deref(),
                models_loading: view.harness_models_loading,
            };
            this.child(render_selection_card(&selection, palette, &mono, cx))
        })
        .children(harnesses.iter().map(|harness| {
            let is_default = selected_harness_id.as_deref() == Some(harness.id.as_str());
            render_harness_card(harness, is_default, palette, &mono)
        }))
        .into_any_element()
}

struct SelectionView<'a> {
    harnesses: &'a [HarnessDefinition],
    selected_harness_id: Option<&'a str>,
    models: &'a [ModelOption],
    selected_model_id: Option<&'a str>,
    models_loading: bool,
}

fn render_selection_card(
    sel: &SelectionView<'_>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let selected_name = sel
        .selected_harness_id
        .and_then(|id| sel.harnesses.iter().find(|h| h.id == id))
        .map(|h| h.name.clone())
        .unwrap_or_else(|| "Selected harness".to_owned());

    let harness_pills = h_flex()
        .flex_wrap()
        .gap(px(6.0))
        .children(sel.harnesses.iter().map(|harness| {
            let active = sel.selected_harness_id == Some(harness.id.as_str());
            render_harness_pill(harness, active, palette, cx)
        }));

    let models_body = if sel.models_loading {
        div()
            .text_xs()
            .text_color(palette.text_muted)
            .child(format!("Querying models from {selected_name}..."))
            .into_any_element()
    } else if sel.models.is_empty() {
        div()
            .text_xs()
            .text_color(palette.text_muted)
            .child("This harness chooses its own default model when a session starts.")
            .into_any_element()
    } else {
        v_flex()
            .gap(px(4.0))
            .children(sel.models.iter().take(12).map(|model| {
                let active = sel.selected_model_id == Some(model.id.as_str());
                render_model_row(model, active, palette, mono, cx)
            }))
            .into_any_element()
    };

    subcard(palette)
        .gap_3()
        .child(
            v_flex()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text_secondary)
                        .child("Default Harness"),
                )
                .child(harness_pills),
        )
        .child(divider(palette))
        .child(
            v_flex()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text_secondary)
                        .child(format!("Models · {selected_name}")),
                )
                .child(models_body),
        )
        .into_any_element()
}

fn render_harness_pill(
    harness: &HarnessDefinition,
    active: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let target_id = harness.id.clone();
    let dot = brand_dot_color(harness.brand, palette);
    h_flex()
        .id(SharedString::from(format!(
            "default-harness-{}",
            harness.id
        )))
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(8.0))
        .border_1()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.hairline_strong)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.bg(palette.composer)
                .border_color(palette.hairline)
                .text_color(palette.text_secondary)
                .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_default_harness(target_id.clone(), cx);
        }))
        .child(harness_brand_icon(harness.brand, 14.0, dot))
        .child(div().text_xs().child(harness.name.clone()))
        .into_any_element()
}

fn render_model_row(
    model: &ModelOption,
    active: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let model_id = model.id.clone();
    let ctx_badge = model.context_window.map(|w| format!("{}k", w / 1_000));
    let fg = if active {
        palette.text_primary
    } else {
        palette.text_body
    };

    h_flex()
        .id(SharedString::from(format!("default-model-{}", model.id)))
        .h(px(30.0))
        .px(px(8.0))
        .gap_2()
        .items_center()
        .justify_between()
        .rounded(px(7.0))
        .cursor_pointer()
        .when(active, |el| el.bg(palette.row_selected))
        .when(!active, |el| el.hover(move |s| s.bg(palette.row_hover)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_default_model(model_id.clone(), cx);
        }))
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(div().w(px(14.0)).flex_shrink_0().when(active, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(palette.accent),
                    )
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(fg)
                        .truncate()
                        .child(model.name.clone()),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .when(model.is_default == Some(true), |el| {
                    el.child(status_badge(
                        "default",
                        palette.accent_surface,
                        palette.accent_text,
                    ))
                })
                .when_some(ctx_badge, |el, label| {
                    el.child(
                        div()
                            .text_xs()
                            .font_family(mono.clone())
                            .text_color(palette.text_muted)
                            .child(label),
                    )
                }),
        )
        .into_any_element()
}

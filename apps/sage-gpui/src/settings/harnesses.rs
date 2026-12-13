//! Harnesses section for `SettingsView`: status-sorted curated harness groups,
//! binary path override drawer, derived models, and custom stdio ACP agents.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex,
    scroll::ScrollableElement as _, v_flex,
};
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::SettingsView;
use super::custom_acp::render_custom_acp_section;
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

    let available: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| matches!(h.install_state.as_str(), "available" | "detecting"))
        .collect();
    let unavailable: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| h.install_state == "unavailable")
        .collect();
    let not_installed: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| {
            !matches!(
                h.install_state.as_str(),
                "available" | "detecting" | "unavailable"
            )
        })
        .collect();

    v_flex()
        .gap_4()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(section_header(
                    "Harnesses",
                    "Auto-discovered out-of-process CLI harnesses, binary path overrides, and custom ACP agents.",
                    palette,
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(action_button(
                            "open-setup-wizard",
                            "Setup wizard…",
                            IconName::Bot,
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.open_onboarding(cx));
                            }),
                        ))
                        .child(action_button(
                            "rediscover-harnesses",
                            if view.rediscovering_harnesses {
                                "Refreshing…"
                            } else {
                                "Refresh discovery"
                            },
                            IconName::RefreshCw,
                            view.rediscovering_harnesses,
                            palette,
                            cx.listener(|this, _, _, cx| this.rediscover_harnesses(cx)),
                        )),
                ),
        )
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
        .when(!available.is_empty(), |el| {
            el.child(render_status_group(
                "Available",
                &available,
                selected_harness_id.as_deref(),
                view,
                palette,
                &mono,
                cx,
            ))
        })
        .when(!unavailable.is_empty(), |el| {
            el.child(render_status_group(
                "Unavailable",
                &unavailable,
                selected_harness_id.as_deref(),
                view,
                palette,
                &mono,
                cx,
            ))
        })
        .when(!not_installed.is_empty(), |el| {
            el.child(render_status_group(
                "Not installed",
                &not_installed,
                selected_harness_id.as_deref(),
                view,
                palette,
                &mono,
                cx,
            ))
        })
        .child(render_custom_acp_section(view, palette, &mono, cx))
        .into_any_element()
}

fn render_status_group(
    heading: &'static str,
    items: &[&HarnessDefinition],
    selected_id: Option<&str>,
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(palette.text_muted)
                .child(format!("{heading} ({})", items.len())),
        )
        .children(items.iter().map(|harness| {
            let is_default = selected_id == Some(harness.id.as_str());
            render_harness_card(view, harness, is_default, palette, mono, cx)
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
            .child(format!("Querying models from {selected_name}…"))
            .into_any_element()
    } else if sel.models.is_empty() {
        div()
            .text_xs()
            .text_color(palette.text_muted)
            .child("This harness chooses its own default model when a session starts.")
            .into_any_element()
    } else {
        v_flex()
            .id("settings-harness-models-list")
            .max_h(px(260.0))
            .gap(px(4.0))
            .overflow_y_scrollbar()
            .children(sel.models.iter().map(|model| {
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
    let unavailable = matches!(
        harness.install_state.as_str(),
        "notInstalled" | "unavailable"
    );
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
        .when(unavailable && !active, |el| el.opacity(0.55))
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

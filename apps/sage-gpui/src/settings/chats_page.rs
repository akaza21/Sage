//! Chats settings page: New Chat Defaults (Harness, scrollable Model up to 200, Effort)
//! and Agent sidebar toggles, delegating title overrides & notifications to `chats_titles.rs`.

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
use super::chats_titles::{render_notifications_and_artifacts_card, render_title_settings_card};
use super::chats_transcript::render_transcript_display_card;
use super::harness_card::brand_dot_color;
use super::harness_readiness::default_selector_harnesses;
use super::ui::{
    divider, section_header, segment_pill, segmented_bar, setting_row, status_badge, subcard,
    switch_control,
};
use crate::theme::{SagePalette, harness_brand_icon};

const MAX_DISPLAYED_MODELS: usize = 200;

pub(super) fn render_chats(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (
        harnesses,
        selected_harness_id,
        selected_model_id,
        selected_effort,
        show_timestamps,
        show_badges,
        auto_pin,
        cached_title_models,
    ) = {
        let s = view.state.read(cx);
        let title_hid =
            resolve_title_harness_id(view, &s.harnesses, s.selected_harness_id.as_deref());
        let cached = title_hid
            .as_deref()
            .map(|hid| s.cached_models_for_harness(hid).to_vec())
            .unwrap_or_default();
        (
            s.harnesses.clone(),
            s.selected_harness_id.clone(),
            s.selected_model_id.clone(),
            s.selected_effort.clone(),
            s.sidebar_show_timestamps,
            s.sidebar_show_badges,
            s.sidebar_auto_pin,
            cached,
        )
    };
    let mono = cx.theme().mono_font_family.clone();
    let titles_on = view.title_prefs.enabled;
    let title_hid = resolve_title_harness_id(view, &harnesses, selected_harness_id.as_deref());
    let title_models: Vec<ModelOption> = if title_hid.as_deref() == selected_harness_id.as_deref()
        && !view.harness_models.is_empty()
    {
        view.harness_models.clone()
    } else {
        cached_title_models
    };

    v_flex()
        .gap_5()
        .child(section_header(
            "Chats",
            "New chat defaults, automatic chat titles, notifications, artifacts, and Agent sidebar display.",
            palette,
        ))
        .when(!harnesses.is_empty(), |el| {
            el.child(render_new_chat_defaults_card(
                view,
                ChatDefaultsProps {
                    harnesses: &harnesses,
                    selected_harness_id: selected_harness_id.as_deref(),
                    selected_model_id: selected_model_id.as_deref(),
                    selected_effort: selected_effort.as_deref(),
                },
                palette,
                &mono,
                cx,
            ))
        })
        .child(render_transcript_display_card(view, palette, cx))
        .child(render_title_settings_card(
            view,
            &harnesses,
            title_hid.as_deref(),
            &title_models,
            titles_on,
            palette,
            cx,
        ))
        .child(render_notifications_and_artifacts_card(view, palette, cx))
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Sidebar Timestamps",
                    "Show relative last-updated timestamps on Agent sidebar chat rows.",
                    palette,
                    switch_control(
                        "chats-sidebar-timestamps",
                        show_timestamps,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.sidebar_show_timestamps = !s.sidebar_show_timestamps;
                                s.persist_agent_rail_view();
                                cx.notify();
                            });
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Sidebar Status Badges",
                    "Show running, approval, and unread status indicators on chat rows.",
                    palette,
                    switch_control(
                        "chats-sidebar-badges",
                        show_badges,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.sidebar_show_badges = !s.sidebar_show_badges;
                                s.persist_agent_rail_view();
                                cx.notify();
                            });
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Auto-Pin Active Chats",
                    "Automatically pin chats to the top of the sidebar when you send a message.",
                    palette,
                    switch_control(
                        "chats-sidebar-auto-pin",
                        auto_pin,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.sidebar_auto_pin = !s.sidebar_auto_pin;
                                s.persist_agent_rail_view();
                                cx.notify();
                            });
                        }),
                    ),
                )),
        )
        .into_any_element()
}

fn resolve_title_harness_id(
    view: &SettingsView,
    harnesses: &[HarnessDefinition],
    selected_harness_id: Option<&str>,
) -> Option<String> {
    view.title_model_harness_id
        .clone()
        .filter(|id| harnesses.iter().any(|h| h.id == *id))
        .or_else(|| selected_harness_id.map(str::to_owned))
        .or_else(|| harnesses.first().map(|h| h.id.clone()))
}

struct ChatDefaultsProps<'a> {
    harnesses: &'a [HarnessDefinition],
    selected_harness_id: Option<&'a str>,
    selected_model_id: Option<&'a str>,
    selected_effort: Option<&'a str>,
}

fn render_new_chat_defaults_card(
    view: &SettingsView,
    props: ChatDefaultsProps<'_>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ChatDefaultsProps {
        harnesses,
        selected_harness_id,
        selected_model_id,
        selected_effort,
    } = props;
    let usable = default_selector_harnesses(harnesses, &view.ui_appearance.disabled_harnesses);
    let selected_name = selected_harness_id
        .and_then(|id| harnesses.iter().find(|h| h.id == id))
        .map(|h| h.name.clone())
        .unwrap_or_else(|| "Selected harness".to_owned());
    let models = &view.harness_models;
    let launched_model = ModelOption::launched(models, selected_model_id);
    let efforts = launched_model
        .and_then(|m| m.effort_levels.as_ref())
        .filter(|v| !v.is_empty());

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
                        .child("New Chat Defaults · Harness"),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(usable.iter().map(|harness| {
                            let active = selected_harness_id == Some(harness.id.as_str());
                            let hid = harness.id.clone();
                            let dot = brand_dot_color(harness.brand, palette);
                            h_flex()
                                .id(SharedString::from(format!("chats-def-harness-{hid}")))
                                .h(px(28.0))
                                .px(px(10.0))
                                .gap(px(6.0))
                                .items_center()
                                .rounded(px(8.0))
                                .border_1()
                                .cursor_pointer()
                                .when(active, |el| {
                                    el.bg(palette.row_selected)
                                        .border_color(palette.accent)
                                        .text_color(palette.text_primary)
                                        .font_medium()
                                })
                                .when(!active, |el| {
                                    el.bg(palette.composer)
                                        .border_color(palette.hairline)
                                        .text_color(palette.text_secondary)
                                        .hover(move |s| {
                                            s.bg(palette.row_hover).text_color(palette.text_primary)
                                        })
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_default_harness(hid.clone(), cx);
                                }))
                                .child(harness_brand_icon(harness.brand, 14.0, dot))
                                .child(div().text_xs().child(harness.name.clone()))
                        })),
                ),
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
                        .child(format!(
                            "Default Model · {selected_name} ({})",
                            models.len().min(MAX_DISPLAYED_MODELS)
                        )),
                )
                .child(if view.harness_models_loading {
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(format!("Querying models from {selected_name}…"))
                        .into_any_element()
                } else if models.is_empty() {
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("This harness chooses its own default model when a session starts.")
                        .into_any_element()
                } else {
                    v_flex()
                        .id("chats-default-models-scroll")
                        .max_h(px(220.0))
                        .gap(px(3.0))
                        .overflow_y_scrollbar()
                        .children(models.iter().take(MAX_DISPLAYED_MODELS).map(|model| {
                            let active = selected_model_id == Some(model.id.as_str());
                            render_default_model_row(model, active, palette, mono, cx)
                        }))
                        .into_any_element()
                }),
        )
        .when_some(efforts, |card, levels| {
            card.child(divider(palette)).child(setting_row(
                "Default Thinking Effort",
                "Initial reasoning effort for new chats using this model.",
                palette,
                segmented_bar(palette)
                    .child(segment_pill(
                        "chats-effort-default",
                        "Default",
                        None,
                        selected_effort.is_none(),
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.select_default_effort(None, cx);
                        }),
                    ))
                    .children(levels.iter().map(|lvl| {
                        let value = lvl.clone();
                        let active = selected_effort == Some(lvl.as_str());
                        segment_pill(
                            format!("chats-effort-{lvl}"),
                            lvl.clone(),
                            None,
                            active,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.select_default_effort(Some(value.clone()), cx);
                            }),
                        )
                    })),
            ))
        })
        .into_any_element()
}

fn render_default_model_row(
    model: &ModelOption,
    active: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let model_id = model.id.clone();
    let ctx_badge = model.context_window.map(|w| format!("{}k", w / 1_000));
    h_flex()
        .id(SharedString::from(format!("chats-model-{}", model.id)))
        .h(px(28.0))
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
                        .text_color(if active {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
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

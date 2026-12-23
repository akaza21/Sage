//! Chats settings page: New Chat Defaults (Harness, scrollable Model up to 200, Effort),
//! Transcript Display, Chat Titles, Notifications & Artifacts, and thread list preferences.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, scroll::ScrollableElement as _,
    v_flex,
};
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::SettingsView;
use super::chats_titles::{
    render_default_model_row, render_notifications_and_artifacts_card, render_title_settings_card,
};
use super::chats_transcript::{render_threads_card, render_transcript_display_card};
use super::harness_card::brand_dot_color;
use super::harness_readiness::{default_selector_harnesses, resolve_displayed_default_harness_id};
use super::ui::{
    SegmentSize, card_row, card_section, divider, linear_card, section_header, segment_pill,
    segmented_bar, setting_row, switch_control,
};
use crate::loading::{SpinnerSize, render_spinner};
use crate::theme::{SagePalette, harness_mark_tinted};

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
    let title_models: Vec<ModelOption> =
        if title_hid == view.harness_models_for && !view.harness_models.is_empty() {
            view.harness_models.clone()
        } else {
            cached_title_models
        };

    type SidebarToggleRow = (
        &'static str,
        &'static str,
        &'static str,
        bool,
        fn(&mut crate::state::WorkbenchState),
    );
    let sidebar_rows: [SidebarToggleRow; 3] = [
        (
            "chats-sidebar-timestamps",
            "Timestamps",
            "Show when each thread was last updated in Threads and Recents.",
            show_timestamps,
            |s| s.sidebar_show_timestamps = !s.sidebar_show_timestamps,
        ),
        (
            "chats-sidebar-badges",
            "Status Badges",
            "Show the status and the unread mark in Threads, Recents, and Peek. Failed, interrupted, and done always show.",
            show_badges,
            |s| s.sidebar_show_badges = !s.sidebar_show_badges,
        ),
        (
            "chats-sidebar-auto-pin",
            "Auto-Pin Active Chats",
            "Automatically pin chats to the top of Recents when you send a message.",
            auto_pin,
            |s| s.sidebar_auto_pin = !s.sidebar_auto_pin,
        ),
    ];
    let mut sidebar_card = linear_card(palette);
    for (idx, (id, title, desc, on, toggle)) in sidebar_rows.into_iter().enumerate() {
        if idx > 0 {
            sidebar_card = sidebar_card.child(divider(palette));
        }
        sidebar_card = sidebar_card.child(setting_row(
            title,
            desc,
            palette,
            switch_control(
                id,
                on,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        toggle(s);
                        s.persist_agent_rail_view();
                        cx.notify();
                    });
                }),
            ),
        ));
    }

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Chats",
            "New chat defaults, transcript display, automatic titles, notifications, and thread lists.",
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
        .child(render_threads_card(view, palette, cx))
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
        .child(card_section(
            "Thread Lists",
            Some("Choose what thread rows show, and pin threads automatically."),
            sidebar_card,
            palette,
        ))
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
        .or_else(|| {
            resolve_displayed_default_harness_id(
                harnesses,
                &view.ui_appearance.disabled_harnesses,
                view.configured_default_harness_id.as_deref(),
                selected_harness_id,
            )
            .map(str::to_owned)
        })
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
    let effective_default_id = resolve_displayed_default_harness_id(
        harnesses,
        &view.ui_appearance.disabled_harnesses,
        view.configured_default_harness_id.as_deref(),
        selected_harness_id,
    );
    let selected_name = effective_default_id
        .and_then(|id| harnesses.iter().find(|h| h.id == id))
        .map(|h| h.name.clone())
        .unwrap_or_else(|| "Selected harness".to_owned());
    // S-018: list & highlight models strictly for `effective_default_id`, never the active chat's
    // harness/model when they differ.
    let models: &[ModelOption] = if view.harness_models_for.as_deref() == effective_default_id {
        &view.harness_models
    } else {
        &[]
    };
    let configured_model = view
        .configured_default_model_id
        .as_deref()
        .or(selected_model_id.filter(|_| effective_default_id == selected_harness_id));
    let configured_effort = view
        .configured_default_effort
        .as_deref()
        .or(selected_effort.filter(|_| effective_default_id == selected_harness_id));
    let launched_model = ModelOption::launched(models, configured_model);
    let active_model_id = launched_model.map(|m| m.id.as_str());
    let efforts = launched_model
        .and_then(|m| m.effort_levels.as_ref())
        .filter(|v| !v.is_empty());

    let card = linear_card(palette)
        .child(
            card_row()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .child("Default Harness"),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(usable.iter().map(|harness| {
                            let active = effective_default_id == Some(harness.id.as_str());
                            let hid = harness.id.clone();
                            let dot = brand_dot_color(harness.brand, palette);
                            h_flex()
                                .id(SharedString::from(format!("chats-def-harness-{hid}")))
                                .h(px(28.0))
                                .px(px(10.0))
                                .gap(px(6.0))
                                .items_center()
                                .rounded(px(7.0))
                                .border_1()
                                .cursor_pointer()
                                .when(active, |el| {
                                    el.bg(palette.row_selected)
                                        .border_color(palette.hairline_strong)
                                        .text_color(palette.text_primary)
                                        .font_medium()
                                })
                                .when(!active, |el| {
                                    el.bg(if palette.is_dark {
                                        palette.card
                                    } else {
                                        palette.window
                                    })
                                    .border_color(palette.hairline)
                                    .text_color(palette.text_secondary)
                                    .hover(move |s| {
                                        s.bg(palette.row_hover).text_color(palette.text_primary)
                                    })
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_default_harness(hid.clone(), cx);
                                }))
                                .child(harness_mark_tinted(
                                    &sage_ui_model::HarnessMark::from_harness(
                                        harness.brand,
                                        &harness.name,
                                        harness.binding_id.as_deref().or(Some(harness.id.as_str())),
                                    ),
                                    14.0,
                                    dot,
                                    &palette,
                                ))
                                .child(div().text_size(px(12.0)).child(harness.name.clone()))
                                .when(active, |el| {
                                    el.child(
                                        Icon::new(IconName::Check)
                                            .size(px(11.5))
                                            .text_color(palette.accent_text),
                                    )
                                })
                        })),
                ),
        )
        .child(divider(palette))
        .child(
            card_row()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .child(format!(
                            "Default Model · {selected_name} ({})",
                            models.len().min(MAX_DISPLAYED_MODELS)
                        )),
                )
                .child(if view.harness_models_loading && models.is_empty() {
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(render_spinner(
                            "chats-models-spinner",
                            SpinnerSize::Xs,
                            palette.text_muted,
                            true,
                        ))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(format!("Loading models for {selected_name}…")),
                        )
                        .into_any_element()
                } else if models.is_empty() {
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("This harness chooses its own default model when a session starts.")
                        .into_any_element()
                } else {
                    v_flex()
                        .id("chats-default-models-scroll")
                        .max_h(px(210.0))
                        .gap(px(2.0))
                        .overflow_y_scrollbar()
                        .children(models.iter().take(MAX_DISPLAYED_MODELS).map(|model| {
                            let active = active_model_id == Some(model.id.as_str());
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
                        configured_effort.is_none(),
                        SegmentSize::Regular,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.select_default_effort(None, cx);
                        }),
                    ))
                    .children(levels.iter().map(|lvl| {
                        let value = lvl.clone();
                        let active = configured_effort == Some(lvl.as_str());
                        segment_pill(
                            format!("chats-effort-{lvl}"),
                            lvl.clone(),
                            None,
                            active,
                            SegmentSize::Regular,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.select_default_effort(Some(value.clone()), cx);
                            }),
                        )
                    })),
            ))
        });

    card_section(
        "New Chat Defaults",
        Some("Choose the harness, model, and reasoning effort used for new conversations."),
        card,
        palette,
    )
    .into_any_element()
}

//! Per-harness Chat Title model override selector, Turn notifications, Artifacts,
//! and SettingsStore persistence actions for `settings/chats_page.rs`.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{ArtifactPreferences, NotificationPreference};

use super::SettingsView;
use super::harness_readiness::default_selector_harnesses;
use super::ui::{
    SegmentSize, card_row, card_section, divider, linear_card, segment_pill, segmented_bar,
    setting_row, status_badge, switch_control,
};
use crate::theme::SagePalette;
use crate::ui::toast;

pub(super) fn render_default_model_row(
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
        .rounded(px(6.0))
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
                            .text_color(palette.accent_text),
                    )
                }))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(if active {
                            palette.text_primary
                        } else {
                            palette.text_secondary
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
                        palette.row_selected,
                        palette.text_secondary,
                    ))
                })
                .when_some(ctx_badge, |el, label| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .font_family(mono.clone())
                            .text_color(palette.text_muted)
                            .child(label),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn render_title_settings_card(
    view: &SettingsView,
    harnesses: &[HarnessDefinition],
    active_title_hid: Option<&str>,
    models: &[ModelOption],
    titles_on: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let title_harnesses =
        default_selector_harnesses(harnesses, &view.ui_appearance.disabled_harnesses);
    let saved_override = active_title_hid
        .and_then(|hid| view.title_prefs.model_overrides.get(hid))
        .cloned();
    let unknown_saved = saved_override
        .as_ref()
        .filter(|id| !models.iter().any(|m| m.id == **id))
        .cloned();

    let card = linear_card(palette)
        .child(setting_row(
            "Auto-Generate Chat Titles",
            "Summarize new conversations into concise sidebar titles automatically.",
            palette,
            switch_control(
                "chats-auto-titles",
                titles_on,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.set_title_enabled(!titles_on, cx);
                }),
            ),
        ))
        .when(titles_on && !title_harnesses.is_empty(), |card| {
            let hid_for_auto = active_title_hid.unwrap_or("").to_owned();
            card.child(divider(palette)).child(
                card_row()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_medium()
                            .text_color(palette.text_primary)
                            .child("Title Generation Model (Per Harness)"),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(title_harnesses.iter().map(|h| {
                                let selected = active_title_hid == Some(h.id.as_str());
                                let target_hid = h.id.clone();
                                segment_pill(
                                    format!("title-harness-{}", h.id),
                                    h.name.clone(),
                                    None,
                                    selected,
                                    SegmentSize::Regular,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.select_title_model_harness(target_hid.clone(), cx);
                                    }),
                                )
                            })),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .child(segment_pill(
                                "title-model-auto",
                                "Auto (fast model)",
                                None,
                                saved_override.is_none(),
                                SegmentSize::Regular,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.set_title_model_override(hid_for_auto.clone(), None, cx);
                                }),
                            ))
                            .when_some(unknown_saved, |row, custom_id| {
                                let hid_c = active_title_hid.unwrap_or("").to_owned();
                                let cid = custom_id.clone();
                                row.child(segment_pill(
                                    format!("title-model-saved-{custom_id}"),
                                    format!("{custom_id} (saved)"),
                                    None,
                                    true,
                                    SegmentSize::Regular,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.set_title_model_override(
                                            hid_c.clone(),
                                            Some(cid.clone()),
                                            cx,
                                        );
                                    }),
                                ))
                            })
                            .children(models.iter().take(24).map(|m| {
                                let active = saved_override.as_deref() == Some(m.id.as_str());
                                let hid_m = active_title_hid.unwrap_or("").to_owned();
                                let mid = m.id.clone();
                                segment_pill(
                                    format!("title-model-{}", m.id),
                                    m.name.clone(),
                                    None,
                                    active,
                                    SegmentSize::Regular,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.set_title_model_override(
                                            hid_m.clone(),
                                            Some(mid.clone()),
                                            cx,
                                        );
                                    }),
                                )
                            })),
                    ),
            )
        });

    card_section(
        "Chat Titles",
        Some("Automatic naming for new conversations and optional per-harness model overrides."),
        card,
        palette,
    )
    .into_any_element()
}

pub(super) fn render_notifications_and_artifacts_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let notif = view.notification_pref;
    let auto_open = view.artifact_prefs.auto_open_artifacts;

    let card = linear_card(palette)
        .child(setting_row(
            "Turn Notifications",
            "Notify when an agent finishes a turn in a background chat.",
            palette,
            segmented_bar(palette)
                .child(segment_pill(
                    "notif-bg-turns",
                    "Background turns",
                    None,
                    notif == NotificationPreference::BackgroundTurns,
                    SegmentSize::Regular,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.set_notification_pref(NotificationPreference::BackgroundTurns, cx);
                    }),
                ))
                .child(segment_pill(
                    "notif-off",
                    "Off",
                    None,
                    notif == NotificationPreference::Off,
                    SegmentSize::Regular,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.set_notification_pref(NotificationPreference::Off, cx);
                    }),
                )),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Auto-Open Artifacts",
            "Automatically reveal new diagrams and documents in the Agent right pane.",
            palette,
            switch_control(
                "chats-auto-open-artifacts",
                auto_open,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.set_artifact_prefs(
                        ArtifactPreferences {
                            auto_open_artifacts: !auto_open,
                        },
                        cx,
                    );
                }),
            ),
        ));

    card_section(
        "Notifications & Artifacts",
        Some("Configure turn completion alerts and right-pane artifact presentation."),
        card,
        palette,
    )
    .into_any_element()
}

impl SettingsView {
    pub(super) fn select_title_model_harness(
        &mut self,
        harness_id: String,
        cx: &mut Context<Self>,
    ) {
        self.title_model_harness_id = Some(harness_id.clone());
        self.state.update(cx, |s, cx| {
            if s.cached_models_for_harness(&harness_id).is_empty() {
                s.request_harness_models_async(harness_id, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn set_title_model_override(
        &mut self,
        harness_id: String,
        model_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if harness_id.is_empty() {
            return;
        }
        let mut next = self.title_prefs.clone();
        match model_id {
            Some(mid) if !mid.trim().is_empty() => {
                next.model_overrides.insert(harness_id, mid);
            }
            _ => {
                next.model_overrides.remove(&harness_id);
            }
        }
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_title_preferences(next) {
            Ok(saved) => {
                self.title_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save title model: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
    }

    pub(super) fn set_notification_pref(
        &mut self,
        pref: NotificationPreference,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_notification_preference(pref) {
            Ok(saved) => {
                self.notification_pref = saved;
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save notification setting: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
    }

    pub(super) fn set_artifact_prefs(
        &mut self,
        prefs: ArtifactPreferences,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_artifact_preferences(prefs) {
            Ok(saved) => {
                self.artifact_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save artifact setting: {err}");
                toast(&self.state, msg, true, cx);
            }
        }
    }
}

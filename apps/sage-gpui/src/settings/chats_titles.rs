//! Per-harness Chat Title model override selector, Turn notifications, Artifacts,
//! and SettingsStore persistence actions for `settings/chats_page.rs`.

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_acp_core::TitlePreferences;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{ArtifactPreferences, NotificationPreference};

use super::SettingsView;
use super::harness_readiness::default_selector_harnesses;
use super::rows::{choice_pills, choice_row, count_badge, row_title, rows_card, switch_row};
use super::ui::{card_row, card_section};
use crate::theme::SagePalette;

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
                    el.child(count_badge("default", palette))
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
) -> Div {
    let title_harnesses =
        default_selector_harnesses(harnesses, &view.ui_appearance.disabled_harnesses);
    let saved_override = active_title_hid
        .and_then(|hid| view.title_prefs.model_overrides.get(hid))
        .cloned();
    let unknown_saved = saved_override
        .as_ref()
        .filter(|id| !models.iter().any(|m| m.id == **id))
        .cloned();

    let mut rows = vec![switch_row(
        "chats-auto-titles",
        "Auto-Generate Chat Titles",
        "Summarize new conversations into concise sidebar titles automatically.",
        titles_on,
        palette,
        cx.listener(move |this, _, _, cx| {
            this.change_title_prefs("title setting", |p| p.enabled = !titles_on, cx);
        }),
    )];
    if titles_on && !title_harnesses.is_empty() {
        let harness_id = active_title_hid.unwrap_or_default().to_owned();
        let harness_choices = title_harnesses.iter().map(|h| {
            (
                format!("title-harness-{}", h.id),
                h.name.clone(),
                h.id.clone(),
            )
        });
        let auto = (
            "title-model-auto".to_owned(),
            "Auto (fast model)".to_owned(),
            None,
        );
        let unknown = unknown_saved.map(|id| {
            (
                format!("title-model-saved-{id}"),
                format!("{id} (saved)"),
                Some(id),
            )
        });
        let known = models.iter().take(24).map(|m| {
            (
                format!("title-model-{}", m.id),
                m.name.clone(),
                Some(m.id.clone()),
            )
        });
        rows.push(
            card_row()
                .gap(px(10.0))
                .child(row_title("Title Generation Model (Per Harness)", palette))
                .child(h_flex().flex_wrap().gap(px(4.0)).children(choice_pills(
                    harness_choices,
                    &harness_id,
                    palette,
                    cx,
                    |this, id, _, cx| this.select_title_model_harness(id, cx),
                )))
                .child(h_flex().flex_wrap().gap(px(4.0)).children(choice_pills(
                    [auto].into_iter().chain(unknown).chain(known),
                    &saved_override,
                    palette,
                    cx,
                    move |this, model, _, cx| {
                        this.set_title_model_override(harness_id.clone(), model, cx);
                    },
                ))),
        );
    }

    card_section(
        "Chat Titles",
        Some("Automatic naming for new conversations and optional per-harness model overrides."),
        rows_card(rows, palette),
        palette,
    )
}

pub(super) fn render_notifications_and_artifacts_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let auto_open = view.artifact_prefs.auto_open_artifacts;
    let rows = [
        choice_row(
            "Turn Notifications",
            "Notify when an agent finishes a turn in a background chat.",
            [
                (
                    "notif-bg-turns",
                    "Background turns",
                    NotificationPreference::BackgroundTurns,
                ),
                ("notif-off", "Off", NotificationPreference::Off),
            ],
            &view.notification_pref,
            palette,
            cx,
            |this, pref, _, cx| {
                let saved = this.settings(cx).set_notification_preference(pref);
                this.keep_saved("notification setting", saved, cx, |this, saved, _| {
                    this.notification_pref = saved;
                });
            },
        ),
        switch_row(
            "chats-auto-open-artifacts",
            "Auto-Open Artifacts",
            "Automatically reveal new diagrams and documents in the Agent right pane.",
            auto_open,
            palette,
            cx.listener(move |this, _, _, cx| {
                let next = ArtifactPreferences {
                    auto_open_artifacts: !auto_open,
                };
                let saved = this.settings(cx).set_artifact_preferences(next);
                this.keep_saved("artifact setting", saved, cx, |this, saved, _| {
                    this.artifact_prefs = saved;
                });
            }),
        ),
    ];

    card_section(
        "Notifications & Artifacts",
        Some("Configure turn completion alerts and right-pane artifact presentation."),
        rows_card(rows, palette),
        palette,
    )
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
        self.change_title_prefs(
            "title model",
            |prefs| match model_id.filter(|id| !id.trim().is_empty()) {
                Some(id) => {
                    prefs.model_overrides.insert(harness_id, id);
                }
                None => {
                    prefs.model_overrides.remove(&harness_id);
                }
            },
            cx,
        );
    }

    fn change_title_prefs(
        &mut self,
        what: &str,
        change: impl FnOnce(&mut TitlePreferences),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.title_prefs.clone();
        change(&mut next);
        let saved = self.settings(cx).set_title_preferences(next);
        self.keep_saved(what, saved, cx, |this, saved, _| this.title_prefs = saved);
    }
}

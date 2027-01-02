use gpui::{
    AnyElement, Context, Div, IntoElement as _, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::{OnboardingMenu, OnboardingView, headline};
use crate::settings::harness_inline::{
    build_attention_explanation, default_agent_pill, default_left_accent_bar,
    harness_status_indicator, render_inline_default_controls, render_needs_attention_panel,
};
use crate::settings::harness_readiness::{
    HarnessAuthDisplay, HarnessCardState, classify_harness_auth, classify_harness_readiness,
    visible_harnesses_grouped,
};
use crate::settings::nav::SettingsSection;
use crate::settings::rows::{buttons, muted_text, note_row, row_title, rows_section, split_row};
use crate::settings::ui::{
    action_button, card_row, chevron_button, disclosure_bar, divider, linear_card, section_heading,
    status_badge, subtle_action_button, switch_control,
};
use sage_gpui_core::theme::{SagePalette, harness_icon};
use sage_gpui_core::ui::{copy_and_toast, picks, tinted_icon};

impl OnboardingView {
    pub(super) fn render_harnesses(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let (harnesses, provider_usage) = {
            let s = self.state.read(cx);
            (s.harnesses.clone(), s.provider_usage.clone())
        };
        let mono = cx.theme().mono_font_family.clone();
        let (ready, needs_attention, not_installed, not_supported) =
            visible_harnesses_grouped(&harnesses);
        let default_id = self.default_harness_id(&harnesses);

        let title = v_flex()
            .flex_1()
            .min_w(px(220.0))
            .gap(px(2.0))
            .child(headline(15.0, "Choose your default coding agent", palette))
            .child(muted_text(
                px(12.0),
                "New chats use your default agent, model and thinking level.",
                palette,
            ));
        let custom = action_button(
            "onboard-custom-acp",
            "Custom agents…",
            IconName::Plus,
            false,
            palette,
            cx.listener(|this, _, _, cx| this.leave_for(SettingsSection::Harnesses, cx)),
        );
        let refresh = action_button(
            "onboard-refresh",
            "Check for agents",
            IconName::RefreshCw,
            false,
            palette,
            picks(&self.state, |s, _, cx| s.recheck_harnesses(cx)),
        );

        let available_rows: Vec<AnyElement> = if ready.is_empty() {
            vec![
                note_row(
                    "No ready local coding agents detected yet. You can install one or continue.",
                    palette,
                )
                .into_any_element(),
            ]
        } else {
            ready
                .iter()
                .map(|harness| {
                    let is_default = default_id == Some(harness.id.as_str());
                    self.render_harness(
                        harness,
                        is_default,
                        provider_usage.as_ref(),
                        palette,
                        &mono,
                        cx,
                    )
                })
                .collect()
        };

        let attention_section = (!needs_attention.is_empty()).then(|| {
            let heading = h_flex()
                .items_center()
                .gap(px(6.0))
                .child(tinted_icon(IconName::TriangleAlert, 14.5, palette.warning))
                .child(section_heading("Needs attention", &palette))
                .child(status_badge(
                    needs_attention.len().to_string(),
                    palette.warning.opacity(0.14),
                    palette.warning,
                ));
            let rows = needs_attention.iter().map(|h| {
                let is_def = default_id == Some(h.id.as_str());
                self.render_harness(h, is_def, provider_usage.as_ref(), palette, &mono, cx)
            });
            rows_section(heading, None, rows, palette)
        });

        let others: Vec<_> = not_installed.into_iter().chain(not_supported).collect();
        let other_section = (!others.is_empty()).then(|| {
            let expanded = self.other_agents_expanded;
            let mut card = linear_card(palette).child(disclosure_bar(
                "onboard-other-agents-toggle",
                "Other detected agents",
                Some(others.len()),
                expanded,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.other_agents_expanded = !this.other_agents_expanded;
                    cx.notify();
                }),
            ));
            if expanded {
                for h in others {
                    card = card.child(divider(palette)).child(self.render_harness(
                        h,
                        false,
                        provider_usage.as_ref(),
                        palette,
                        &mono,
                        cx,
                    ));
                }
            }
            card
        });

        v_flex()
            .gap(px(16.0))
            .child(split_row(title, buttons([custom, refresh])))
            .child(rows_section(
                "Available on this device",
                None,
                available_rows,
                palette,
            ))
            .children(attention_section)
            .children(other_section)
    }

    fn render_harness(
        &self,
        harness: &HarnessDefinition,
        is_default: bool,
        provider_usage: Option<&sage_db::provider_usage::ProviderUsageSummary>,
        palette: SagePalette,
        mono: &gpui::SharedString,
        cx: &Context<Self>,
    ) -> AnyElement {
        let readiness = classify_harness_readiness(harness);
        let supported = readiness != HarnessCardState::NotSupported;
        let enabled = self.ui_appearance.is_harness_enabled(&harness.id);
        let auth = classify_harness_auth(harness, readiness, provider_usage);
        let signed_in = auth == HarnessAuthDisplay::SignedIn;
        let show_default = is_default
            && enabled
            && matches!(
                readiness,
                HarnessCardState::Ready
                    | HarnessCardState::Detecting
                    | HarnessCardState::NeedsSignIn
            );
        let needs_attention = matches!(
            readiness,
            HarnessCardState::NeedsSetup | HarnessCardState::NeedsSignIn
        );
        let review_open =
            needs_attention && self.review_path_harness_id.as_deref() == Some(harness.id.as_str());
        let version = harness
            .version
            .as_ref()
            .map(|v| muted_text(px(11.5), format!("v{v}"), palette).font_family(mono.clone()));
        let status = harness_status_indicator(harness, readiness, signed_in, palette);

        let inline_defaults = show_default.then(|| {
            let models = if self.harness_models_for.as_deref() == Some(harness.id.as_str()) {
                self.harness_models.as_slice()
            } else {
                &[]
            };
            let entity_m = cx.entity();
            let entity_e = cx.entity();
            render_inline_default_controls(
                "ob",
                models,
                self.harness_models_loading,
                self.configured_default_model_id.as_deref(),
                self.configured_default_effort.as_deref(),
                self.default_panel_bounds.clone(),
                palette,
                move |anchor, _, cx| {
                    entity_m.update(cx, |this, cx| {
                        this.open_menu = Some((OnboardingMenu::Model, anchor));
                        cx.notify();
                    });
                },
                move |anchor, _, cx| {
                    entity_e.update(cx, |this, cx| {
                        this.open_menu = Some((OnboardingMenu::Effort, anchor));
                        cx.notify();
                    });
                },
            )
        });

        let review_panel = review_open.then(|| {
            let explanation = build_attention_explanation(harness, readiness, None);
            let hid = harness.id.clone();
            render_needs_attention_panel(
                "ob",
                harness,
                explanation,
                harness.resolved_path.clone(),
                self.state.clone(),
                palette,
                mono,
                self.state.read(cx).active_host_id().is_local(),
                cx.listener(move |this, _, window, cx| {
                    this.choose_harness_binary(hid.clone(), window, cx);
                }),
                picks(&self.state, |s, _, cx| s.recheck_harnesses(cx)),
            )
        });

        v_flex()
            .relative()
            .w_full()
            .min_w_0()
            .when(!enabled && !review_open, |row| row.opacity(0.68))
            .when(show_default, |row| {
                row.bg(palette.accent_surface.opacity(0.28))
                    .child(default_left_accent_bar(palette))
            })
            .child(
                card_row()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .justify_between()
                            .items_center()
                            .gap_x_3()
                            .gap_y_2()
                            .child(
                                h_flex()
                                    .gap(px(10.0))
                                    .flex_1()
                                    .min_w(px(200.0))
                                    .items_center()
                                    .child(harness_icon(harness, 18.0, &palette))
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_x(px(8.0))
                                            .gap_y(px(2.0))
                                            .child(row_title(harness.name.clone(), palette))
                                            .children(version)
                                            .child(status),
                                    ),
                            )
                            .child(buttons(self.harness_buttons(
                                harness,
                                readiness,
                                show_default,
                                needs_attention,
                                review_open,
                                supported,
                                palette,
                                cx,
                            ))),
                    )
                    .children(inline_defaults)
                    .children(review_panel),
            )
            .into_any_element()
    }

    #[expect(clippy::too_many_arguments, reason = "UI row button parameters")]
    fn harness_buttons(
        &self,
        harness: &HarnessDefinition,
        readiness: HarnessCardState,
        show_default: bool,
        needs_attention: bool,
        review_open: bool,
        supported: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let id = &harness.id;
        let enabled = self.ui_appearance.is_harness_enabled(id);
        let missing = readiness == HarnessCardState::NotInstalled;
        let unavailable = matches!(
            readiness,
            HarnessCardState::NotInstalled | HarnessCardState::NeedsSetup
        );
        let mut btns = Vec::new();
        if show_default {
            btns.push(default_agent_pill(palette).into_any_element());
        } else if sage_gpui_core::state::is_default_harness_eligible(
            harness,
            &self.ui_appearance.disabled_harnesses,
        ) {
            let chosen = id.clone();
            btns.push(
                subtle_action_button(
                    format!("onboard-use-{id}"),
                    "Make default",
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        let defaults = this.state.read(cx).new_chat_defaults_for(&chosen);
                        this.save_defaults(defaults, cx);
                        this.harness_models.clear();
                        this.harness_models_for = None;
                        this.refresh_default_models(cx);
                    }),
                )
                .into_any_element(),
            );
        }
        if readiness == HarnessCardState::NeedsSignIn && harness.sign_in.is_some() {
            let sign_id = id.clone();
            btns.push(
                action_button(
                    format!("onboard-signin-{id}"),
                    "Sign in",
                    IconName::SquareTerminal,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.complete_onboarding(cx);
                            state.sign_in_to_harness(sign_id.clone(), cx);
                        });
                    }),
                )
                .into_any_element(),
            );
        }
        if needs_attention {
            let rev_id = id.clone();
            btns.push(
                chevron_button(
                    format!("onboard-review-path-{id}"),
                    if review_open {
                        "Hide details"
                    } else {
                        "Review path"
                    },
                    review_open,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        if this.review_path_harness_id.as_deref() == Some(rev_id.as_str()) {
                            this.review_path_harness_id = None;
                        } else {
                            this.review_path_harness_id = Some(rev_id.clone());
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
        }
        if let Some(command) = harness.install_command.clone().filter(|_| missing) {
            btns.push(
                action_button(
                    format!("onboard-copy-{id}"),
                    "Copy install",
                    IconName::Copy,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        copy_and_toast(&this.state, command.clone(), "Copied install command.", cx);
                    }),
                )
                .into_any_element(),
            );
        }
        if supported {
            let toggle_id = id.clone();
            let sw = switch_control(
                format!("onboard-enable-{id}"),
                format!("Use {}", harness.name),
                !unavailable && enabled,
                palette,
                cx.listener(move |this, _, _, cx| {
                    if !unavailable {
                        this.set_enabled(&toggle_id, !enabled, cx);
                    }
                }),
            );
            btns.push(if unavailable {
                div().opacity(0.45).child(sw).into_any_element()
            } else {
                sw.into_any_element()
            });
        }
        btns
    }
}

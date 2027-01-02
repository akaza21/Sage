use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};

use super::{OnboardingView, headline};
use crate::settings::harness_readiness::{
    HarnessCardState, card_status_summary, classify_harness_readiness,
    is_harness_visible_in_settings,
};
use crate::settings::nav::SettingsSection;
use crate::settings::rows::{buttons, muted_text, row_title, rows_card, split_row};
use crate::settings::ui::{action_button, status_badge, subtle_action_button, switch_control};
use sage_gpui_core::theme::{SagePalette, harness_icon};
use sage_gpui_core::ui::copy_and_toast;

impl OnboardingView {
    pub(super) fn render_harnesses(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let default_id = state.selected_harness_id.clone();
        let mut harnesses = state.harnesses.clone();
        harnesses.retain(is_harness_visible_in_settings);
        harnesses.sort_by_key(first_choices_first);
        let ready = harnesses.iter().filter(|h| is_installed(h)).count();
        let detail =
            format!("{ready} ready locally. Toggle availability, sign in, or pick your default.");
        let title = v_flex()
            .flex_1()
            .min_w(px(220.0))
            .gap(px(2.0))
            .child(headline(15.0, "Connect your local agents", palette))
            .child(muted_text(px(12.0), detail, palette));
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
            "Refresh",
            IconName::RefreshCw,
            false,
            palette,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.start_harness_refresh_with_toast("Checking harnesses…", cx);
                });
            }),
        );
        let rows = harnesses.iter().map(|harness| {
            let is_default = default_id.as_ref() == Some(&harness.id);
            self.render_harness(harness, is_default, palette, cx)
        });
        let list = rows_card(rows, palette)
            .id("onboard-harness-list")
            .max_h(px(340.0))
            .overflow_y_scrollbar();
        v_flex()
            .gap(px(14.0))
            .child(split_row(title, buttons([custom, refresh])))
            .child(list)
    }

    fn render_harness(
        &self,
        harness: &HarnessDefinition,
        is_default: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Div {
        let mono = &cx.theme().mono_font_family;
        let readiness = classify_harness_readiness(harness);
        let supported = readiness != HarnessCardState::NotSupported;
        let enabled = self.ui_appearance.is_harness_enabled(&harness.id);
        let calm = (palette.row_selected, palette.text_muted);
        let problem = (palette.danger_surface, palette.danger);
        let (badge, (bg, fg)) = match readiness {
            HarnessCardState::NotSupported => ("Not supported yet", calm),
            HarnessCardState::Detecting => ("Checking…", calm),
            HarnessCardState::NeedsSignIn => {
                ("Needs sign-in", (palette.row_selected, palette.warning))
            }
            HarnessCardState::Ready => ("Ready", (palette.diff_add_bg, palette.success)),
            HarnessCardState::NotInstalled => ("Not installed", calm),
            HarnessCardState::NeedsSetup if is_too_old(harness) => ("Update required", problem),
            HarnessCardState::NeedsSetup => ("Needs setup", problem),
        };
        let place = harness.resolved_path.as_ref();
        let place = place.or(harness.install_command.as_ref());
        let subtitle = if supported {
            let place = place.unwrap_or(&harness.description).clone();
            muted_text(px(11.5), place, palette)
                .font_family(mono.clone())
                .truncate()
        } else {
            muted_text(px(11.5), card_status_summary(harness, readiness), palette)
        };
        let version = harness.version.as_ref().map(|version| {
            muted_text(px(11.5), format!("v{version}"), palette).font_family(mono.clone())
        });
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap_x_3()
            .gap_y_2()
            .px(px(14.0))
            .py(px(11.0))
            .when(is_default, |row| row.bg(palette.row_selected))
            .when(!enabled, |row| row.opacity(0.62))
            .child(
                h_flex()
                    .gap(px(10.0))
                    .flex_1()
                    .min_w(px(220.0))
                    .child(harness_icon(harness, 18.0, &palette))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .child(row_title(harness.name.clone(), palette))
                                    .children(version)
                                    .child(status_badge(badge, bg, fg).py(px(1.5))),
                            )
                            .child(subtitle),
                    ),
            )
            .child(buttons(
                self.harness_buttons(harness, readiness, is_default, palette, cx),
            ))
    }

    fn harness_buttons(
        &self,
        harness: &HarnessDefinition,
        readiness: HarnessCardState,
        is_default: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let id = &harness.id;
        let enabled = self.ui_appearance.is_harness_enabled(id);
        let missing = readiness == HarnessCardState::NotInstalled;
        let mut buttons = Vec::new();
        if is_installed(harness) && enabled && is_default {
            let badge = status_badge("Default", palette.accent_surface, palette.accent_text);
            buttons.push(badge.into_any_element());
        } else if is_installed(harness) && enabled {
            let chosen = id.clone();
            let choose = cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    let defaults = state.new_chat_defaults_for(&chosen);
                    if let Err(err) = state.change_new_chat_defaults(defaults, cx) {
                        state.push_toast(format!("Could not save default harness: {err}"), true);
                    }
                });
            });
            let button = subtle_action_button(format!("onboard-use-{id}"), "Use", palette, choose);
            buttons.push(button.into_any_element());
        }
        if !missing && !is_too_old(harness) && harness.sign_in.is_some() {
            let id = id.clone();
            buttons.push(
                action_button(
                    format!("onboard-signin-{id}"),
                    "Sign in",
                    IconName::SquareTerminal,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.complete_onboarding(cx);
                            state.sign_in_to_harness(id.clone(), cx);
                        });
                    }),
                )
                .into_any_element(),
            );
        }
        if let Some(command) = harness.install_command.clone().filter(|_| missing) {
            let install_id = id.clone();
            let install_name = harness.name.clone();
            let install_cmd = command.clone();
            buttons.push(
                action_button(
                    format!("onboard-install-{id}"),
                    "Install",
                    IconName::SquareTerminal,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.complete_onboarding(cx);
                            state.install_harness_in_terminal(
                                install_id.clone(),
                                install_name.clone(),
                                install_cmd.clone(),
                                cx,
                            );
                        });
                    }),
                )
                .into_any_element(),
            );
            buttons.push(
                subtle_action_button(
                    format!("onboard-copy-{id}"),
                    "Copy",
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        copy_and_toast(&this.state, command.clone(), "Copied install command.", cx);
                    }),
                )
                .into_any_element(),
            );
        }
        if missing {
            buttons.push(
                action_button(
                    format!("onboard-locate-{id}"),
                    "Locate…",
                    IconName::FolderOpen,
                    false,
                    palette,
                    cx.listener(|this, _, _, cx| this.leave_for(SettingsSection::Harnesses, cx)),
                )
                .into_any_element(),
            );
        }
        if readiness != HarnessCardState::NotSupported {
            let id = id.clone();
            buttons.push(
                switch_control(
                    format!("onboard-enable-{id}"),
                    format!("Use {}", harness.name),
                    enabled,
                    palette,
                    cx.listener(move |this, _, _, cx| this.set_enabled(&id, !enabled, cx)),
                )
                .into_any_element(),
            );
        }
        buttons
    }

    fn set_enabled(&mut self, harness_id: &str, enabled: bool, cx: &mut Context<Self>) {
        let disabled = self.state.update(cx, |state, cx| {
            state.set_harness_enabled(harness_id, enabled, cx)
        });
        if let Ok(disabled) = disabled {
            self.ui_appearance.disabled_harnesses = disabled;
            cx.notify();
        }
    }
}

fn is_installed(harness: &HarnessDefinition) -> bool {
    harness.install_state == "available"
}

fn is_too_old(harness: &HarnessDefinition) -> bool {
    harness.unavailable_reason == Some(HarnessUnavailableReason::VersionTooOld)
}

fn first_choices_first(harness: &HarnessDefinition) -> (bool, u8, usize) {
    const FIRST: [&str; 5] = ["claude-code", "codex", "antigravity", "pi", "opencode"];
    let rank = FIRST.iter().position(|id| *id == harness.id);
    let readiness = match harness.install_state.as_str() {
        "available" => 0,
        "detecting" => 1,
        "unavailable" => 2,
        _ => 3,
    };
    (rank.is_none(), readiness, rank.unwrap_or(FIRST.len()))
}

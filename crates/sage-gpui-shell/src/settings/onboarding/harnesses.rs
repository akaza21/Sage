mod installer;

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, IconName, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};

use super::{OnboardingView, headline};
use crate::settings::add_harness_modal::AddHarnessTab;
use crate::settings::harness_readiness::{
    HarnessCardState, classify_harness_readiness, installable_missing_harnesses,
    is_discovered_or_configured, should_auto_expand_installer,
};
use crate::settings::rows::{buttons, muted_text, row_title, rows_card, split_row};
use crate::settings::ui::{action_button, status_badge, subtle_action_button, switch_control};
use sage_gpui_core::theme::{SagePalette, harness_icon};

impl OnboardingView {
    pub(super) fn render_harnesses(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let (default_id, all_harnesses, installs) = {
            let state = self.state.read(cx);
            (
                state.selected_harness_id.clone(),
                state.harnesses.clone(),
                state.session_import.harness_installs.clone(),
            )
        };
        let mono = cx.theme().mono_font_family.clone();
        let mut discovered: Vec<&HarnessDefinition> = all_harnesses
            .iter()
            .filter(|h| is_discovered_or_configured(h, &self.harness_overrides))
            .collect();
        discovered.sort_by_key(|h| first_choices_first(h));

        let ready = discovered.iter().filter(|h| is_installed(h)).count();
        let auto_expand = should_auto_expand_installer(&all_harnesses, &self.harness_overrides);
        let detail = if ready > 0 {
            let noun = if ready == 1 { "agent" } else { "agents" };
            format!("{ready} {noun} ready locally. Pick your default or add another agent.")
        } else if !discovered.is_empty() {
            "Finish sign-in or setup below to start chatting.".to_owned()
        } else if auto_expand {
            "No agents detected yet. Install a supported CLI below or point Sage to a binary."
                .to_owned()
        } else {
            "Checking for installed coding agents…".to_owned()
        };

        let title = v_flex()
            .flex_1()
            .min_w(px(220.0))
            .gap(px(2.0))
            .child(headline(15.0, "Connect your local agents", palette))
            .child(muted_text(px(12.0), detail, palette));
        let add = action_button(
            "onboard-add-harness",
            "Add / Install harness",
            IconName::Plus,
            false,
            palette,
            cx.listener(|this, _, window, cx| {
                this.open_add_harness_modal(AddHarnessTab::Install, None, window, cx);
            }),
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

        let body = if auto_expand {
            let rows = installable_missing_harnesses(&all_harnesses)
                .into_iter()
                .map(|h| {
                    self.render_auto_installer_row(h, installs.get(&h.id), palette, &mono, cx)
                });
            rows_card(rows, palette)
                .id("onboard-auto-installer-list")
                .debug_selector(|| "onboard-auto-installer-list".to_owned())
        } else {
            let rows = discovered.iter().map(|h| {
                let is_default = default_id.as_ref() == Some(&h.id);
                self.render_discovered_row(h, is_default, palette, &mono, cx)
            });
            rows_card(rows, palette)
                .id("onboard-harness-list")
                .debug_selector(|| "onboard-harness-list".to_owned())
        };

        v_flex()
            .gap(px(14.0))
            .child(split_row(title, buttons([add, refresh])))
            .child(body.max_h(px(340.0)).overflow_y_scrollbar())
    }

    fn render_discovered_row(
        &self,
        harness: &HarnessDefinition,
        is_default: bool,
        palette: SagePalette,
        mono: &SharedString,
        cx: &Context<Self>,
    ) -> Div {
        let readiness = classify_harness_readiness(harness);
        let enabled = self.ui_appearance.is_harness_enabled(&harness.id);
        let (badge, bg, fg) = discovered_badge(harness, readiness, palette);
        let place = harness
            .resolved_path
            .as_ref()
            .unwrap_or(&harness.description)
            .clone();
        let version = harness
            .version
            .as_ref()
            .map(|v| muted_text(px(11.5), format!("v{v}"), palette).font_family(mono.clone()));
        let row_id = harness.id.clone();
        h_flex()
            .debug_selector(move || format!("onboard-harness-row-{row_id}"))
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
                            .child(
                                muted_text(px(11.5), place, palette)
                                    .font_family(mono.clone())
                                    .truncate(),
                            ),
                    ),
            )
            .child(buttons(
                self.discovered_buttons(harness, is_default, palette, cx),
            ))
    }

    fn discovered_buttons(
        &self,
        harness: &HarnessDefinition,
        is_default: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let id = &harness.id;
        let enabled = self.ui_appearance.is_harness_enabled(id);
        let mut acts = Vec::new();
        if is_installed(harness) && enabled && is_default {
            acts.push(
                status_badge("Default", palette.accent_surface, palette.accent_text)
                    .into_any_element(),
            );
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
            acts.push(
                subtle_action_button(format!("onboard-use-{id}"), "Use", palette, choose)
                    .into_any_element(),
            );
        }
        if !is_too_old(harness) && harness.sign_in.is_some() {
            let sign_id = id.clone();
            acts.push(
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
        let toggle_id = id.clone();
        acts.push(
            switch_control(
                format!("onboard-enable-{id}"),
                format!("Use {}", harness.name),
                enabled,
                palette,
                cx.listener(move |this, _, _, cx| this.set_enabled(&toggle_id, !enabled, cx)),
            )
            .into_any_element(),
        );
        acts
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

fn discovered_badge(
    harness: &HarnessDefinition,
    readiness: HarnessCardState,
    palette: SagePalette,
) -> (&'static str, gpui::Hsla, gpui::Hsla) {
    match readiness {
        HarnessCardState::Detecting => ("Checking…", palette.row_selected, palette.text_muted),
        HarnessCardState::NeedsSignIn => ("Needs sign-in", palette.row_selected, palette.warning),
        HarnessCardState::Ready => ("Ready", palette.diff_add_bg, palette.success),
        HarnessCardState::NeedsSetup if is_too_old(harness) => {
            ("Update required", palette.danger_surface, palette.danger)
        }
        HarnessCardState::NeedsSetup | HarnessCardState::NotInstalled => {
            ("Needs setup", palette.danger_surface, palette.danger)
        }
        HarnessCardState::NotSupported => ("Unavailable", palette.row_selected, palette.text_muted),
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

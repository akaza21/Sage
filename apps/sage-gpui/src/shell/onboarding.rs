//! First-run Setup Wizard modal: Step 1 (Harnesses readiness & default), Step 2 (Device & Workspace).

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window, div, px, relative,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName as AssetIcon;

use super::onboarding_cards::{pill_btn, render_harness_row};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct OnboardingView {
    state: Entity<WorkbenchState>,
    step: usize,
    device_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl OnboardingView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let detected = state.read(cx).local_device_name().to_owned();
        let device_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Local device name");
            input.set_value(detected, window, cx);
            input
        });
        let input_sub = cx.subscribe_in(&device_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            step: 0,
            device_input,
            _subscriptions: vec![input_sub, state_sub],
        }
    }

    pub(super) fn reset_to_step_zero(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = 0;
        let current_name = self.state.read(cx).local_device_name().to_owned();
        self.device_input
            .update(cx, |inp, cx| inp.set_value(current_name, window, cx));
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let typed = self.device_input.read(cx).value().trim().to_owned();
        let current = self.state.read(cx).local_device_name().to_owned();
        self.state.update(cx, |s, cx| {
            if !typed.is_empty() && typed != current {
                let _ = s.rename_local_device(Some(&typed), cx);
            }
            s.complete_onboarding(cx);
        });
    }

    fn render_step_harnesses(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let mono = cx.theme().mono_font_family.clone();
        let (mut harnesses, selected_id) = {
            let s = self.state.read(cx);
            (s.harnesses.clone(), s.selected_harness_id.clone())
        };
        harnesses.sort_by_key(|h| {
            let primary_rank = match h.id.as_str() {
                "codex" => 0u8,
                "antigravity" => 1,
                "claude-code" => 2,
                "pi" => 3,
                _ => 4,
            };
            let ready_rank = match h.install_state.as_str() {
                "available" => 0u8,
                "detecting" => 1,
                "unavailable" => 2,
                _ => 3,
            };
            (primary_rank >= 4, ready_rank, primary_rank)
        });
        let ready_count = harnesses
            .iter()
            .filter(|h| h.install_state == "available")
            .count();

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text_primary)
                                    .child("Choose your coding harnesses"),
                            )
                            .child(div().text_xs().text_color(palette.text_muted).child(
                                format!(
                                    "{ready_count} ready locally. Sign in, install missing CLIs, or locate custom paths."
                                ),
                            )),
                    )
                    .child(pill_btn(
                        "onboard-refresh",
                        "Refresh",
                        Some(IconName::RefreshCw),
                        false,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .read(cx)
                                .runtime
                                .spawn_refresh_harnesses_and_caches();
                            this.state.update(cx, |s, cx| {
                                s.push_toast("Refreshing harness discovery…", false);
                                cx.notify();
                            });
                        }),
                    )),
            )
            .child(
                v_flex()
                    .id("onboard-harness-list")
                    .max_h(px(330.0))
                    .gap_2()
                    .overflow_y_scrollbar()
                    .children(harnesses.iter().map(|h| {
                        let is_default = selected_id.as_deref() == Some(h.id.as_str());
                        render_harness_row(h, is_default, palette, &mono, &self.state)
                    })),
            )
            .into_any_element()
    }

    fn render_step_workspace(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let (detected_os, projects_count) = {
            let s = self.state.read(cx);
            (s.device_prefs.detected_os_name.clone(), s.projects.len())
        };
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded(px(10.0))
                    .bg(palette.subcard)
                    .border_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(AssetIcon::Laptop)
                                    .small()
                                    .text_color(palette.text_muted),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text_primary)
                                    .child("Local device name"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(format!(
                                "Shown in the composer footer and sidebar rows. Auto-detected: {detected_os}."
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.device_input).small()),
                            )
                            .child(pill_btn(
                                "onboard-reset-device",
                                "Reset",
                                Some(IconName::Undo),
                                false,
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    let detected = this.state.update(cx, |s, cx| {
                                        let _ = s.rename_local_device(None, cx);
                                        s.local_device_name().to_owned()
                                    });
                                    this.device_input.update(cx, |inp, cx| {
                                        inp.set_value(detected, window, cx)
                                    });
                                }),
                            )),
                    ),
            )
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded(px(10.0))
                    .bg(palette.subcard)
                    .border_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Icon::new(IconName::FolderOpen)
                                            .small()
                                            .text_color(palette.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(palette.text_primary)
                                            .child("Open a workspace folder (optional)"),
                                    ),
                            )
                            .child(pill_btn(
                                "onboard-open-folder",
                                "Open folder…",
                                Some(IconName::FolderOpen),
                                false,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    crate::state::prompt_open_project_folder(
                                        this.state.clone(),
                                        cx,
                                    );
                                }),
                            )),
                    )
                    .child(div().text_xs().text_color(palette.text_muted).child(
                        if projects_count > 0 {
                            format!(
                                "{projects_count} project folder ready. You can switch or add more anytime."
                            )
                        } else {
                            "You can also start a private chat immediately without attaching a project folder."
                                .to_owned()
                        },
                    )),
            )
            .into_any_element()
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let step_label = if self.step == 0 {
            "Step 1 of 2 · Harnesses"
        } else {
            "Step 2 of 2 · Device & Workspace"
        };

        v_flex()
            .w(px(640.0))
            .max_w(relative(0.92))
            .max_h(relative(0.86))
            .rounded(px(16.0))
            .bg(palette.popover)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .h(px(48.0))
                    .px_4()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(AssetIcon::Sparkles)
                                    .small()
                                    .text_color(palette.accent),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.text_primary)
                                    .child("Welcome to Sage"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(step_label),
                            ),
                    )
                    .child(pill_btn(
                        "onboard-skip",
                        "Skip",
                        None,
                        false,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| s.complete_onboarding(cx));
                        }),
                    )),
            )
            .child(div().p_4().child(if self.step == 0 {
                self.render_step_harnesses(palette, cx)
            } else {
                self.render_step_workspace(palette, cx)
            }))
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .child(if self.step == 0 {
                        pill_btn(
                            "onboard-open-settings",
                            "Advanced settings…",
                            Some(IconName::Settings),
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| {
                                    s.complete_onboarding(cx);
                                    s.open_settings_section(SettingsSection::Harnesses, cx);
                                });
                            }),
                        )
                    } else {
                        pill_btn(
                            "onboard-back",
                            "Back",
                            Some(IconName::ArrowLeft),
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.step = 0;
                                cx.notify();
                            }),
                        )
                    })
                    .child(if self.step == 0 {
                        pill_btn(
                            "onboard-next",
                            "Continue",
                            Some(IconName::ArrowRight),
                            true,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.step = 1;
                                cx.notify();
                            }),
                        )
                    } else {
                        pill_btn(
                            "onboard-start",
                            "Start using Sage",
                            Some(IconName::Check),
                            true,
                            palette,
                            cx.listener(|this, _, _, cx| this.finish(cx)),
                        )
                    }),
            )
    }
}

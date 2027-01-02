//! Zero-found inline curated installer rows for Onboarding Step 2.

use gpui::{
    AnyElement, Context, Div, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::event::{WireHarnessInstallProgress, WireHarnessInstallState};

use super::super::OnboardingView;
use crate::settings::add_harness_modal::{AddHarnessTab, render_install_status_tail};
use crate::settings::rows::{buttons, muted_text, row_title, split_row};
use crate::settings::ui::{action_button, subtle_action_button};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::{SagePalette, harness_icon};
use sage_gpui_core::ui::copy_and_toast;

impl OnboardingView {
    pub(super) fn render_auto_installer_row(
        &self,
        harness: &HarnessDefinition,
        progress: Option<&WireHarnessInstallProgress>,
        palette: SagePalette,
        mono: &SharedString,
        cx: &Context<Self>,
    ) -> Div {
        let running = progress.is_some_and(|p| p.state == WireHarnessInstallState::Running);
        let acts = self.auto_installer_buttons(harness, running, palette, cx);
        let subtitle = harness
            .install_command
            .clone()
            .unwrap_or_else(|| harness.description.clone());
        let title = h_flex()
            .gap(px(10.0))
            .flex_1()
            .min_w(px(200.0))
            .child(harness_icon(harness, 18.0, &palette))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(row_title(harness.name.clone(), palette))
                    .child(
                        muted_text(px(11.5), subtitle, palette)
                            .font_family(mono.clone())
                            .truncate(),
                    ),
            );
        v_flex()
            .w_full()
            .px(px(14.0))
            .py(px(11.0))
            .gap(px(8.0))
            .child(split_row(title, buttons(acts)))
            .when_some(progress, |col, p| {
                col.child(render_install_status_tail(p, palette, mono))
            })
    }

    fn auto_installer_buttons(
        &self,
        harness: &HarnessDefinition,
        running: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let id = &harness.id;
        if running {
            let cancel_id = id.clone();
            return vec![
                busy_button(format!("onboard-busy-{id}"), "Installing…", palette)
                    .into_any_element(),
                action_button(
                    format!("onboard-cancel-{id}"),
                    "Cancel",
                    IconName::Close,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.cancel_curated_harness_install(&cancel_id, cx));
                    }),
                )
                .into_any_element(),
            ];
        }
        let quick_id = id.clone();
        let mut acts = vec![
            action_button(
                format!("onboard-quick-install-{id}"),
                "Install",
                IconName::ArrowDown,
                false,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.start_curated_harness_install(quick_id.clone(), cx);
                    });
                }),
            )
            .into_any_element(),
        ];
        if let Some(command) = harness.install_command.clone() {
            let (t_id, t_name, t_cmd) = (id.clone(), harness.name.clone(), command.clone());
            acts.push(
                action_button(
                    format!("onboard-install-{id}"),
                    "Terminal",
                    IconName::SquareTerminal,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, cx| {
                            s.complete_onboarding(cx);
                            s.install_harness_in_terminal(
                                t_id.clone(),
                                t_name.clone(),
                                t_cmd.clone(),
                                cx,
                            );
                        });
                    }),
                )
                .into_any_element(),
            );
            acts.push(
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
        let locate_id = id.clone();
        acts.push(
            action_button(
                format!("onboard-locate-{id}"),
                "Locate…",
                IconName::FolderOpen,
                false,
                palette,
                cx.listener(move |this, _, window, cx| {
                    this.open_add_harness_modal(
                        AddHarnessTab::Locate,
                        Some(locate_id.clone()),
                        window,
                        cx,
                    );
                }),
            )
            .into_any_element(),
        );
        acts
    }
}

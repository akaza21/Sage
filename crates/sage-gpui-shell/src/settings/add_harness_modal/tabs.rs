//! Tab body renderers (`Install`, `Locate binary…`, `Custom ACP`) for `AddHarnessModal`.

use gpui::{
    Context, Div, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, Textarea};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_acp_core::MAX_CUSTOM_ACP_AGENTS;
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::event::WireHarnessInstallState;

use super::{AddHarnessModal, render_install_status_tail};
use crate::settings::harness_readiness::{
    installable_missing_harnesses, locatable_curated_harnesses,
};
use crate::settings::rows::{
    buttons, error_text, input_well, muted_text, row_title, rows_card, split_row,
};
use crate::settings::ui::{SegmentSize, action_button, card_row, segment_pill, segmented_bar};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::{SagePalette, harness_icon};
use sage_gpui_core::ui::copy_and_toast;

impl AddHarnessModal {
    pub(super) fn render_install_tab(
        &self,
        harnesses: &[HarnessDefinition],
        palette: SagePalette,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let missing = installable_missing_harnesses(harnesses);
        if missing.is_empty() {
            return v_flex()
                .gap(px(8.0))
                .child(row_title(
                    "All curated coding agents are already installed",
                    palette,
                ))
                .child(muted_text(
                    px(12.0),
                    "Use Locate binary… to point to another copy, or Custom ACP to add a stdio agent.",
                    palette,
                ));
        }
        let installs = self.state.read(cx).session_import.harness_installs.clone();
        let rows = missing.into_iter().map(|h| {
            let hid = h.id.clone();
            let hname = h.name.clone();
            let progress = installs.get(&hid);
            let running = progress.is_some_and(|p| p.state == WireHarnessInstallState::Running);
            let cmd = h.install_command.clone();
            let acts = self.install_row_buttons(&hid, &hname, cmd.as_deref(), running, palette, cx);
            let title = h_flex()
                .flex_1()
                .min_w(px(180.0))
                .gap(px(10.0))
                .child(harness_icon(h, 18.0, &palette))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(row_title(h.name.clone(), palette))
                        .child(muted_text(px(11.5), h.description.clone(), palette).truncate()),
                );
            card_row()
                .gap(px(8.0))
                .child(split_row(title, buttons(acts)))
                .when_some(cmd, |row, command| {
                    row.child(
                        muted_text(px(11.0), command, palette)
                            .font_family(mono.clone())
                            .truncate(),
                    )
                })
                .when_some(progress, |row, p| {
                    row.child(render_install_status_tail(p, palette, mono))
                })
        });
        rows_card(rows, palette)
    }

    fn install_row_buttons(
        &self,
        hid: &str,
        hname: &str,
        cmd: Option<&str>,
        running: bool,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Vec<sage_gpui_core::ui::CanDisable> {
        if running {
            let cancel_id = hid.to_owned();
            return vec![
                busy_button(format!("ahm-busy-{hid}"), "Installing…", palette),
                action_button(
                    format!("ahm-cancel-{hid}"),
                    "Cancel",
                    IconName::Close,
                    false,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.state
                            .update(cx, |s, cx| s.cancel_curated_harness_install(&cancel_id, cx));
                    }),
                ),
            ];
        }
        let install_id = hid.to_owned();
        let mut acts = vec![action_button(
            format!("ahm-install-{hid}"),
            "Install",
            IconName::ArrowDown,
            false,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.start_curated_harness_install(install_id.clone(), cx)
                });
            }),
        )];
        if let Some(command) = cmd {
            let (t_id, t_name, t_cmd) = (hid.to_owned(), hname.to_owned(), command.to_owned());
            let copy_cmd = command.to_owned();
            let close = self.on_close.clone();
            acts.push(action_button(
                format!("ahm-terminal-{hid}"),
                "Terminal",
                IconName::SquareTerminal,
                false,
                palette,
                cx.listener(move |this, _, window, cx| {
                    close(window, cx);
                    this.state.update(cx, |s, cx| {
                        s.install_harness_in_terminal(
                            t_id.clone(),
                            t_name.clone(),
                            t_cmd.clone(),
                            cx,
                        );
                    });
                }),
            ));
            acts.push(action_button(
                format!("ahm-copy-{hid}"),
                "Copy",
                IconName::Copy,
                false,
                palette,
                cx.listener(move |this, _, _, cx| {
                    copy_and_toast(&this.state, copy_cmd.clone(), "Copied install command.", cx);
                }),
            ));
        }
        acts
    }

    pub(super) fn render_locate_tab(
        &self,
        harnesses: &[HarnessDefinition],
        palette: SagePalette,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected = self.locate_harness_id.as_deref();
        let pills = locatable_curated_harnesses(harnesses).into_iter().map(|h| {
            let hid = h.id.clone();
            segment_pill(
                format!("ahm-locate-pick-{}", h.id),
                h.name.clone(),
                None,
                selected == Some(h.id.as_str()),
                SegmentSize::Regular,
                palette,
                cx.listener(move |this, _, window, cx| {
                    this.select_locate_harness(hid.clone(), window, cx);
                }),
            )
        });
        let bin_val = self.locate_bin_input.read(cx).value().trim().to_owned();
        let banner = self.locate_verify_result.as_ref().map(|res| {
            let (icon, fg, bg, msg) = match res {
                Ok(v) => (
                    IconName::CircleCheck,
                    palette.success,
                    palette.diff_add_bg,
                    format!("Verified: {}", v.version_output),
                ),
                Err(e) => (
                    IconName::CircleAlert,
                    palette.danger,
                    palette.danger_surface,
                    e.clone(),
                ),
            };
            h_flex()
                .px(px(10.0))
                .py(px(6.0))
                .gap(px(6.0))
                .rounded(px(7.0))
                .bg(bg)
                .child(Icon::new(icon).xsmall().text_color(fg))
                .child(
                    muted_text(px(11.5), msg, palette)
                        .font_family(mono.clone())
                        .text_color(fg)
                        .flex_1()
                        .min_w_0(),
                )
        });
        let verify_btn = if self.locate_verifying {
            busy_button("ahm-locate-verify", "Verifying…", palette)
        } else {
            action_button(
                "ahm-locate-verify",
                "Verify",
                IconName::Check,
                bin_val.is_empty(),
                palette,
                cx.listener(|this, _, _, cx| this.verify_locate_binary(cx)),
            )
        };
        let save_btn = action_button(
            "ahm-locate-save",
            "Save binary",
            IconName::Check,
            bin_val.is_empty() || self.locate_harness_id.is_none(),
            palette,
            cx.listener(|this, _, window, cx| this.save_locate_binary(window, cx)),
        );
        v_flex()
            .gap(px(12.0))
            .child(field(
                "Harness",
                segmented_bar(palette).children(pills),
                palette,
            ))
            .child(field(
                "Executable Path",
                h_flex()
                    .gap(px(6.0))
                    .child(
                        input_well(Input::new(&self.locate_bin_input), palette.well(), palette)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(action_button(
                        "ahm-locate-browse",
                        "Browse…",
                        IconName::FolderOpen,
                        false,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.browse_executable(
                                this.locate_bin_input.clone(),
                                "Select harness executable",
                                true,
                                window,
                                cx,
                            );
                        }),
                    )),
                palette,
            ))
            .child(buttons([verify_btn, save_btn]))
            .children(banner)
    }

    pub(super) fn render_custom_tab(&self, palette: SagePalette, cx: &mut Context<Self>) -> Div {
        let at_limit = self.custom_acp_count >= MAX_CUSTOM_ACP_AGENTS;
        let save = if self.custom_busy {
            busy_button("ahm-custom-save", "Saving…", palette)
        } else {
            action_button(
                "ahm-custom-save",
                "Save agent",
                IconName::Check,
                at_limit,
                palette,
                cx.listener(|this, _, window, cx| this.save_custom_acp(window, cx)),
            )
        };
        v_flex()
            .gap(px(12.0))
            .when(at_limit, |col| {
                col.child(error_text(
                    format!("Maximum of {MAX_CUSTOM_ACP_AGENTS} custom ACP agents reached."),
                    palette,
                ))
            })
            .child(field(
                "Display Name",
                input_well(Input::new(&self.custom_name_input), palette.well(), palette),
                palette,
            ))
            .child(field(
                "Executable Path",
                h_flex()
                    .gap(px(6.0))
                    .child(
                        input_well(Input::new(&self.custom_exe_input), palette.well(), palette)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(action_button(
                        "ahm-custom-browse",
                        "Browse…",
                        IconName::FolderOpen,
                        false,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.browse_executable(
                                this.custom_exe_input.clone(),
                                "Select custom ACP agent executable",
                                false,
                                window,
                                cx,
                            );
                        }),
                    )),
                palette,
            ))
            .child(field(
                "Arguments (optional, one per line)",
                div()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(palette.well())
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .child(
                        Textarea::new(&self.custom_args_input)
                            .appearance(false)
                            .bordered(false),
                    ),
                palette,
            ))
            .child(muted_text(
                px(11.5),
                "Do not put API keys here. The agent reads them from your environment variables.",
                palette,
            ))
            .child(buttons([save]))
    }
}

fn field(label: &'static str, content: impl IntoElement, palette: SagePalette) -> Div {
    v_flex()
        .gap(px(5.0))
        .child(muted_text(px(12.0), label, palette))
        .child(content)
}

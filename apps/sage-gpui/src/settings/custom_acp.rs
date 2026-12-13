//! `Your ACP agents` section inside Settings -> Harnesses (up to 4 custom stdio ACP agents)
//! with Edit support, multiline one-argument-per-line editing, and secret/platform guidance.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    IconName, Sizable as _, StyledExt as _, h_flex,
    input::{Input, Textarea},
    v_flex,
};
use sage_acp_core::MAX_CUSTOM_ACP_AGENTS;

use super::SettingsView;
use super::ui::{action_button, divider, meta_kv, subcard};
use crate::theme::SagePalette;

pub(super) fn render_custom_acp_section(
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let agents = &view.custom_acp_agents;
    let can_add = agents.len() < MAX_CUSTOM_ACP_AGENTS;
    let busy = view.custom_acp_busy;

    v_flex()
        .gap_2()
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(200.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.text_secondary)
                                .child(format!(
                                    "YOUR ACP AGENTS ({}/{MAX_CUSTOM_ACP_AGENTS})",
                                    agents.len()
                                )),
                        )
                        .child(
                            div().text_xs().text_color(palette.text_muted).child(
                                "Register custom local stdio ACP-compatible CLI executables.",
                            ),
                        ),
                )
                .when(can_add && !view.custom_acp_form_open, |row| {
                    row.child(action_button(
                        "custom-acp-open-form",
                        "Add ACP agent",
                        IconName::Plus,
                        busy,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.open_new_custom_acp_form(window, cx);
                        }),
                    ))
                }),
        )
        .children(agents.iter().map(|agent| {
            let agent_id = agent.id.clone();
            let agent_for_edit = agent.clone();
            let args_text = (!agent.args.is_empty()).then(|| agent.args.join(" "));
            let env_text = (!agent.env.is_empty()).then(|| agent.env.join(", "));
            subcard(palette)
                .gap_1p5()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child(agent.name.clone()),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(action_button(
                                    format!("custom-acp-edit-{}", agent.id),
                                    "Edit",
                                    IconName::Settings2,
                                    busy,
                                    palette,
                                    cx.listener(move |this, _, window, cx| {
                                        this.edit_custom_acp_agent(
                                            agent_for_edit.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                                .child(action_button(
                                    format!("custom-acp-del-{}", agent.id),
                                    if busy { "Working…" } else { "Remove" },
                                    IconName::Delete,
                                    busy,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        this.remove_custom_acp_agent(agent_id.clone(), cx);
                                    }),
                                )),
                        ),
                )
                .child(meta_kv(
                    "Executable",
                    agent.executable.clone(),
                    palette,
                    mono,
                ))
                .when_some(args_text, |el, args| {
                    el.child(meta_kv("Arguments", args, palette, mono))
                })
                .when_some(env_text, |el, env| {
                    el.child(meta_kv("Env Vars", env, palette, mono))
                })
        }))
        .when(view.custom_acp_form_open, |col| {
            col.child(
                subcard(palette)
                    .gap_2p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.text_primary)
                            .child(if view.editing_custom_acp_id.is_some() {
                                "Edit Custom ACP Agent"
                            } else {
                                "New Custom ACP Agent"
                            }),
                    )
                    .child(divider(palette))
                    .child(field_box(
                        "Display Name",
                        &view.custom_acp_name_input,
                        palette,
                    ))
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(if cfg!(windows) {
                                        "Executable Path (absolute local .exe)"
                                    } else {
                                        "Executable Path (absolute local executable)"
                                    }),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.0))
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(7.0))
                                            .bg(palette.composer)
                                            .border_1()
                                            .border_color(palette.hairline_strong)
                                            .child(
                                                Input::new(&view.custom_acp_exe_input)
                                                    .small()
                                                    .appearance(false)
                                                    .bordered(false),
                                            ),
                                    )
                                    .child(action_button(
                                        "custom-acp-browse-exe",
                                        "Browse…",
                                        IconName::FolderOpen,
                                        false,
                                        palette,
                                        cx.listener(|this, _, window, cx| {
                                            this.browse_custom_acp_exe(window, cx);
                                        }),
                                    )),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("Arguments (optional, one argument per line)"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(4.0))
                                    .rounded(px(7.0))
                                    .bg(palette.composer)
                                    .border_1()
                                    .border_color(palette.hairline_strong)
                                    .child(
                                        Textarea::new(&view.custom_acp_args_input)
                                            .appearance(false)
                                            .bordered(false),
                                    ),
                            )
                            .child(
                                div().text_xs().text_color(palette.text_dim).child(
                                    "Do not put API keys or tokens here; pass environment variable names below.",
                                ),
                            ),
                    )
                    .child(field_box(
                        "Pass-through Env Var Names (optional, comma-separated)",
                        &view.custom_acp_env_input,
                        palette,
                    ))
                    .child(
                        h_flex()
                            .pt_1()
                            .gap(px(6.0))
                            .child(action_button(
                                "custom-acp-save",
                                if busy { "Saving…" } else { "Save agent" },
                                IconName::Check,
                                busy,
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.save_custom_acp_agent(window, cx);
                                }),
                            ))
                            .child(action_button(
                                "custom-acp-cancel",
                                "Cancel",
                                IconName::Close,
                                false,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.editing_custom_acp_id = None;
                                    this.custom_acp_form_open = false;
                                    cx.notify();
                                }),
                            )),
                    ),
            )
        })
        .into_any_element()
}

fn field_box(
    label: &'static str,
    input: &gpui::Entity<gpui_component::input::InputState>,
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap(px(4.0))
        .child(div().text_xs().text_color(palette.text_muted).child(label))
        .child(
            div()
                .px_2()
                .py(px(2.0))
                .rounded(px(7.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(Input::new(input).small().appearance(false).bordered(false)),
        )
}

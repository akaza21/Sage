//! `Custom Agents` section inside Settings -> Harnesses (up to 4 custom stdio agents)
//! with unified Linear multi-row card layout, Edit support, and multiline arg editing.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, SharedString, Styled,
    div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, StyledExt as _, h_flex,
    input::{Input, Textarea},
    v_flex,
};
use sage_acp_core::MAX_CUSTOM_ACP_AGENTS;

use super::SettingsView;
use super::ui::{
    action_button, card_row, divider, linear_card, meta_kv, subsection_header_with_right,
};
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

    let mut card = linear_card(palette);
    if agents.is_empty() && !view.custom_acp_form_open {
        card = card.child(
            card_row().child(
                div()
                    .text_size(px(12.5))
                    .text_color(palette.text_muted)
                    .child("No custom ACP agents registered yet."),
            ),
        );
    } else {
        for (idx, agent) in agents.iter().enumerate() {
            if idx > 0 {
                card = card.child(divider(palette));
            }
            let agent_id = agent.id.clone();
            let agent_for_edit = agent.clone();
            let args_text = (!agent.args.is_empty()).then(|| agent.args.join(" "));
            let env_text = (!agent.env.is_empty()).then(|| agent.env.join(", "));
            card = card.child(
                card_row()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .min_w_0()
                                    .child(
                                        Icon::new(IconName::SquareTerminal)
                                            .size(px(16.0))
                                            .text_color(palette.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_medium()
                                            .text_color(palette.text_primary)
                                            .truncate()
                                            .child(agent.name.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_shrink_0()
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
                                        if busy { "Removing…" } else { "Remove" },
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
                    }),
            );
        }
    }

    if view.custom_acp_form_open {
        if !agents.is_empty() {
            card = card.child(divider(palette));
        }
        card = card.child(render_custom_acp_form(view, busy, palette, cx));
    }

    let add_btn = div().when(can_add && !view.custom_acp_form_open, |el| {
        el.child(action_button(
            "custom-acp-open-form",
            "Add custom agent",
            IconName::Plus,
            busy,
            palette,
            cx.listener(|this, _, window, cx| {
                this.open_new_custom_acp_form(window, cx);
            }),
        ))
    });

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .child(subsection_header_with_right(
            format!("Custom agents ({}/{MAX_CUSTOM_ACP_AGENTS})", agents.len()),
            Some("Register custom local coding agents (ACP stdio executables).".into()),
            add_btn,
            palette,
        ))
        .child(card)
        .into_any_element()
}

fn render_custom_acp_form(
    view: &SettingsView,
    busy: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let field_bg = if palette.is_dark {
        palette.card
    } else {
        palette.window
    };

    card_row()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_medium()
                .text_color(palette.text_primary)
                .child(if view.editing_custom_acp_id.is_some() {
                    "Edit Custom ACP Agent"
                } else {
                    "New Custom ACP Agent"
                }),
        )
        .child(field_box(
            "Display Name",
            &view.custom_acp_name_input,
            field_bg,
            palette,
        ))
        .child(
            v_flex()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(12.0))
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
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .h(px(30.0))
                                .px(px(9.0))
                                .items_center()
                                .rounded(px(7.0))
                                .bg(field_bg)
                                .border_1()
                                .border_color(palette.hairline_strong)
                                .child(
                                    div().flex_1().min_w_0().text_size(px(12.5)).child(
                                        Input::new(&view.custom_acp_exe_input)
                                            .small()
                                            .appearance(false)
                                            .bordered(false),
                                    ),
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
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Arguments (optional, one argument per line)"),
                )
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(7.0))
                        .bg(field_bg)
                        .border_1()
                        .border_color(palette.hairline_strong)
                        .child(
                            Textarea::new(&view.custom_acp_args_input)
                                .appearance(false)
                                .bordered(false),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child("Do not put API keys here; pass environment variable names below."),
                ),
        )
        .child(field_box(
            "Pass-through Env Var Names (optional, comma-separated)",
            &view.custom_acp_env_input,
            field_bg,
            palette,
        ))
        .child(
            h_flex()
                .pt(px(2.0))
                .gap(px(8.0))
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
        )
        .into_any_element()
}

fn field_box(
    label: &'static str,
    input: &gpui::Entity<gpui_component::input::InputState>,
    bg: gpui::Hsla,
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            h_flex()
                .debug_selector(|| label.to_owned())
                .h(px(30.0))
                .px(px(9.0))
                .items_center()
                .rounded(px(7.0))
                .bg(bg)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .child(Input::new(input).small().appearance(false).bordered(false)),
                ),
        )
}

//! `Custom Agents` section inside Settings -> Harnesses (up to 4 custom stdio agents)
//! with unified Linear multi-row card layout, Edit support, and multiline arg editing.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Icon, IconName, h_flex,
    input::{Input, Textarea},
    v_flex,
};
use sage_acp_core::MAX_CUSTOM_ACP_AGENTS;

use super::SettingsView;
use super::rows::{input_well, muted_text, note_row, row_title, section_with_right};
use super::ui::{action_button, card_row, divider, linear_card, meta_kv};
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
        card = card.child(note_row("No custom ACP agents registered yet.", palette));
    } else {
        for (idx, agent) in agents.iter().enumerate() {
            if idx > 0 {
                card = card.child(divider(palette));
            }
            let agent_id = agent.id.clone();
            let agent_for_edit = agent.clone();
            let args_text = (!agent.args.is_empty()).then(|| agent.args.join(" "));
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
                                    .child(row_title(agent.name.clone(), palette).truncate()),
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

    section_with_right(
        format!("Custom agents ({}/{MAX_CUSTOM_ACP_AGENTS})", agents.len()),
        "Register custom local coding agents (ACP stdio executables).",
        add_btn,
        card,
        palette,
    )
    .into_any_element()
}

fn render_custom_acp_form(
    view: &SettingsView,
    busy: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let bg = palette.well();
    let title = if view.editing_custom_acp_id.is_some() {
        "Edit Custom ACP Agent"
    } else {
        "New Custom ACP Agent"
    };
    let executable = if cfg!(windows) {
        "Executable Path (absolute local .exe)"
    } else {
        "Executable Path (absolute local executable)"
    };
    let warning = "Do not put API keys here. The agent reads them from your environment variables.";

    card_row()
        .gap(px(12.0))
        .child(row_title(title, palette))
        .child(
            field("Display Name", palette).child(
                input_well(Input::new(&view.custom_acp_name_input), bg, palette)
                    .debug_selector(|| "Display Name".to_owned()),
            ),
        )
        .child(
            field(executable, palette).child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(
                        input_well(Input::new(&view.custom_acp_exe_input), bg, palette)
                            .flex_1()
                            .min_w_0(),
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
            field("Arguments (optional, one argument per line)", palette)
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(6.0))
                        .rounded(px(7.0))
                        .bg(bg)
                        .border_1()
                        .border_color(palette.hairline_strong)
                        .child(
                            Textarea::new(&view.custom_acp_args_input)
                                .appearance(false)
                                .bordered(false),
                        ),
                )
                .child(muted_text(px(11.5), warning, palette)),
        )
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
                    cx.listener(|this, _, _, cx| this.save_custom_acp_agent(cx)),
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

fn field(label: &'static str, palette: SagePalette) -> Div {
    v_flex()
        .gap(px(5.0))
        .child(muted_text(px(12.0), label, palette))
}

//! `Custom Agents` section inside Settings -> Harnesses (up to 4 custom stdio agents)
//! with unified Linear multi-row card layout, Edit support, and multiline arg editing.

use gpui::{Context, Div, InteractiveElement as _, ParentElement, SharedString, Styled, div, px};
use gpui_component::{
    IconName, h_flex,
    input::{Input, Textarea},
    v_flex,
};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::{CustomAcpAgent, MAX_CUSTOM_ACP_AGENTS};

use super::SettingsView;
use super::rows::{
    buttons, input_well, muted_text, note_row, row_title, rows_card, section_with_right, split_row,
};
use super::ui::{action_button, card_row, meta_kv};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::tinted_icon;

pub(super) fn render_custom_acp_section(
    view: &SettingsView,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let agents = &view.custom_acp_agents;
    let can_add = agents.len() < MAX_CUSTOM_ACP_AGENTS;
    let busy = view.custom_acp_busy;

    let form_open = view.custom_acp_form_open;

    let mut rows: Vec<_> = (agents.iter())
        .map(|agent| render_agent(agent, busy, palette, mono, cx))
        .collect();
    if form_open {
        rows.push(render_custom_acp_form(view, busy, palette, cx));
    } else if rows.is_empty() {
        rows.push(note_row("No custom ACP agents registered yet.", palette));
    }

    let add = (can_add && !form_open).then(|| {
        action_button(
            "custom-acp-open-form",
            "Add custom agent",
            IconName::Plus,
            busy,
            palette,
            cx.listener(|this, _, window, cx| this.open_new_custom_acp_form(window, cx)),
        )
    });

    section_with_right(
        format!("Custom agents ({}/{MAX_CUSTOM_ACP_AGENTS})", agents.len()),
        "Register custom local coding agents (ACP stdio executables).",
        buttons(add),
        rows_card(rows, palette),
        palette,
    )
}

fn render_agent(
    agent: &CustomAcpAgent,
    busy: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &Context<SettingsView>,
) -> Div {
    let (edited, removed_id) = (agent.clone(), agent.id.clone());
    let edit = action_button(
        format!("custom-acp-edit-{}", agent.id),
        "Edit",
        AssetIcon::Pencil,
        busy,
        palette,
        cx.listener(move |this, _, window, cx| {
            this.edit_custom_acp_agent(edited.clone(), window, cx);
        }),
    );
    let remove = if busy {
        busy_button(format!("custom-acp-del-{}", agent.id), "Removing…", palette)
    } else {
        action_button(
            format!("custom-acp-del-{}", agent.id),
            "Remove",
            AssetIcon::Trash,
            busy,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.remove_custom_acp_agent(removed_id.clone(), cx);
            }),
        )
    };
    let icon = tinted_icon(IconName::SquareTerminal, 16.0, palette.text_muted);
    let title = h_flex()
        .gap(px(10.0))
        .min_w_0()
        .child(icon)
        .child(row_title(agent.name.clone(), palette).truncate());
    let executable = agent.executable.clone();
    let args = (!agent.args.is_empty()).then(|| agent.args.join(" "));
    card_row()
        .gap(px(8.0))
        .child(split_row(title, buttons([edit, remove])).flex_nowrap())
        .child(meta_kv("Executable", executable, palette, mono))
        .children(args.map(|args| meta_kv("Arguments", args, palette, mono)))
}

fn render_custom_acp_form(
    view: &SettingsView,
    busy: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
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
                .child(if busy {
                    busy_button("custom-acp-save", "Saving…", palette)
                } else {
                    action_button(
                        "custom-acp-save",
                        "Save agent",
                        IconName::Check,
                        busy,
                        palette,
                        cx.listener(|this, _, _, cx| this.save_custom_acp_agent(cx)),
                    )
                })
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
}

fn field(label: &'static str, palette: SagePalette) -> Div {
    v_flex()
        .gap(px(5.0))
        .child(muted_text(px(12.0), label, palette))
}

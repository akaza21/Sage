//! T3 Code-style discovered-only Harnesses section for `SettingsView`:
//! top `Local Agents` summary card (`+ Add / Install harness`, `Import sessions…`, setup wizard,
//! recheck, default agent selector, CLI update check), collapsible background session import panel,
//! strictly discovered groups (`Installed Agents`, `Needs Setup or Sign-In`), zero-found inline
//! curated installer, and `Custom Agents` (shown only when registered).

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Div, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Styled, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;
use sage_host_protocol::event::WireHarnessInstallState;
use sage_host_protocol::id::HostId;

use super::SettingsView;
use super::add_harness_modal::{
    AddHarnessModal, AddHarnessTab, CloseModalCallback, render_install_status_tail,
};
use super::custom_acp::render_custom_acp_section;
use super::harness_card::{harness_pill, render_harness_row};
use super::harness_readiness::{
    default_selector_harnesses, discovered_harnesses_grouped, installable_missing_harnesses,
    should_auto_expand_installer, summarize_harnesses,
};
use super::import_sessions_panel::render_import_sessions_section;
use super::rows::{
    buttons, copy_button, muted_text, page, row_title, rows_card, rows_section, split_row,
    switch_row, title_and_detail,
};
use super::ui::{action_button, card_row, icon_action_button};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::{SagePalette, harness_icon};
use sage_gpui_core::ui::picks;

impl SettingsView {
    pub(super) fn open_add_harness_modal(
        &mut self,
        tab: AddHarnessTab,
        initial_harness_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.weak_entity();
        let on_close: CloseModalCallback = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.add_harness_modal = None;
                let rt = this.state.read(cx).runtime.clone();
                this.load_harness_overrides(&rt);
                this.custom_acp_agents = rt.custom_acp_agents();
                cx.notify();
            });
        });
        self.add_harness_modal = Some(cx.new(|cx| {
            AddHarnessModal::new(
                self.state.clone(),
                tab,
                initial_harness_id,
                on_close,
                window,
                cx,
            )
        }));
        cx.notify();
    }
}

pub(super) fn render_harnesses(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (harnesses, provider_usage, show_import) = {
        let s = view.state.read(cx);
        (
            s.harnesses.clone(),
            s.provider_usage.clone(),
            s.session_import.panel_open || s.session_import.is_running(),
        )
    };
    let mono = cx.theme().mono_font_family.clone();
    let (ready, needs_attention) =
        discovered_harnesses_grouped(&harnesses, &view.harness_overrides);
    let auto_expand = should_auto_expand_installer(&harnesses, &view.harness_overrides);
    let default_id = view.default_harness_id(&harnesses);
    let groups = [
        (
            "Installed Agents",
            "Ready for new Agent chats and background runs.",
            ready,
        ),
        (
            "Needs Setup or Sign-In",
            "Complete authentication or resolve binary issues to enable these agents.",
            needs_attention,
        ),
    ];
    let groups = groups.into_iter().filter(|(_, _, items)| !items.is_empty());
    let show_custom = !view.custom_acp_agents.is_empty() || view.custom_acp_form_open;

    page(
        "Harnesses",
        "Discovered coding agents, default agent selection, and session import.",
        palette,
    )
    .child(render_local_agents_card(
        view, &harnesses, default_id, palette, cx,
    ))
    .when(show_import, |col| {
        col.child(render_import_sessions_section(&view.state, palette, cx))
    })
    .children(groups.map(|(heading, subtitle, items)| {
        let rows = items.iter().map(|harness| {
            let is_default = default_id == Some(harness.id.as_str());
            render_harness_row(
                view,
                harness,
                is_default,
                provider_usage.as_ref(),
                palette,
                &mono,
                cx,
            )
        });
        let heading = format!("{heading} ({})", items.len());
        rows_section(heading, subtitle, rows, palette)
    }))
    .when(auto_expand, |col| {
        col.child(render_empty_installer_section(
            view, &harnesses, palette, &mono, cx,
        ))
    })
    .when(show_custom, |col| {
        col.child(render_custom_acp_section(view, palette, &mono, cx))
    })
    .into_any_element()
}

fn render_local_agents_card(
    view: &SettingsView,
    harnesses: &[HarnessDefinition],
    default_id: Option<&str>,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let disabled = &view.ui_appearance.disabled_harnesses;
    let summary = summarize_harnesses(harnesses, disabled).format_summary();
    let usable = default_selector_harnesses(harnesses, disabled);
    let update_check_on = view.harness_update_check;
    let state = view.state.read(cx);
    let heading = match state.active_host_id() {
        HostId::Local => "Local Agents".to_owned(),
        remote => format!("Agents on {}", state.host_display_name(&remote)),
    };
    let import_open = state.session_import.panel_open;

    let add_harness = action_button(
        "settings-add-harness",
        "Add / Install harness",
        IconName::Plus,
        false,
        palette,
        cx.listener(|this, _, window, cx| {
            this.open_add_harness_modal(AddHarnessTab::Install, None, window, cx);
        }),
    );
    let import_btn = action_button(
        "settings-import-sessions",
        if import_open {
            "Hide import"
        } else {
            "Import sessions…"
        },
        IconName::ArrowDown,
        false,
        palette,
        picks(&view.state, |s, _, cx| s.toggle_import_panel(cx)),
    );
    let wizard = action_button(
        "open-setup-wizard",
        "Setup wizard",
        IconName::Bot,
        false,
        palette,
        cx.listener(|this, _, _, cx| {
            this.state.update(cx, |s, cx| s.open_onboarding(cx));
        }),
    );
    let is_rechecking = view.state.read(cx).is_rechecking_harnesses();
    let recheck = icon_action_button(
        "rediscover-harnesses",
        IconName::RefreshCw,
        if is_rechecking {
            "Checking installed harnesses…"
        } else {
            "Recheck installed harnesses"
        },
        is_rechecking,
        palette,
        picks(&view.state, |s, _, cx| s.recheck_harnesses(cx)),
    );
    let icon = h_flex()
        .size(px(30.0))
        .rounded(px(7.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .justify_center()
        .flex_shrink_0()
        .child(
            Icon::new(IconName::Bot)
                .size(px(15.0))
                .text_color(palette.text_primary),
        );
    let title = h_flex()
        .flex_1()
        .min_w(px(200.0))
        .gap(px(12.0))
        .child(icon)
        .child(title_and_detail(
            heading,
            muted_text(px(12.0), summary, palette),
            palette,
        ));
    let summary_row = card_row().child(split_row(
        title,
        buttons([add_harness, import_btn, wizard, recheck]),
    ));

    let default_row = (!usable.is_empty()).then(|| {
        let pills = usable.iter().map(|harness| {
            let active = default_id == Some(harness.id.as_str());
            harness_pill(
                "default-harness",
                harness,
                active,
                palette.hairline_strong,
                palette,
                cx,
            )
        });
        card_row()
            .gap(px(10.0))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(row_title("Default Agent", palette))
                    .child(muted_text(
                        px(12.0),
                        "Selected automatically when starting a new chat.",
                        palette,
                    )),
            )
            .child(h_flex().flex_wrap().gap(px(6.0)).children(pills))
    });
    let update_row = switch_row(
        "harnesses-update-check",
        "Check for CLI updates",
        "Periodically check release feeds for newer harness CLI versions.",
        update_check_on,
        palette,
        cx.listener(move |this, _, _, cx| this.set_harness_update_check(!update_check_on, cx)),
    );
    let rows = [Some(summary_row), default_row, Some(update_row)];
    rows_card(rows.into_iter().flatten(), palette)
}

fn render_empty_installer_section(
    view: &SettingsView,
    harnesses: &[HarnessDefinition],
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let installs = view.state.read(cx).session_import.harness_installs.clone();
    let rows = installable_missing_harnesses(harnesses)
        .into_iter()
        .map(|harness| {
            let progress = installs.get(&harness.id);
            render_empty_installer_row(view, harness, progress, palette, mono, cx)
        });
    rows_section(
        "Install a Coding Agent",
        "No supported agents were detected yet. Install one below or point Sage to an existing binary.",
        rows,
        palette,
    )
    .debug_selector(|| "settings-empty-installer".to_owned())
}

fn render_empty_installer_row(
    view: &SettingsView,
    harness: &HarnessDefinition,
    progress: Option<&sage_host_protocol::event::WireHarnessInstallProgress>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> Div {
    let hid = harness.id.clone();
    let running = progress.is_some_and(|p| p.state == WireHarnessInstallState::Running);
    let cmd = harness.install_command.clone();
    let mut acts = Vec::new();
    if running {
        let cancel_id = hid.clone();
        acts.push(busy_button(
            format!("hc-oneclick-busy-{hid}"),
            "Installing…",
            palette,
        ));
        acts.push(action_button(
            format!("hc-oneclick-cancel-{hid}"),
            "Cancel",
            IconName::Close,
            false,
            palette,
            picks(&view.state, move |s, _, cx| {
                s.cancel_curated_harness_install(&cancel_id, cx);
            }),
        ));
    } else {
        let quick_id = hid.clone();
        acts.push(action_button(
            format!("hc-oneclick-install-{hid}"),
            "Quick install",
            IconName::ArrowDown,
            false,
            palette,
            picks(&view.state, move |s, _, cx| {
                s.start_curated_harness_install(quick_id.clone(), cx);
            }),
        ));
        if let Some(command) = cmd.clone() {
            let (t_id, t_name, t_cmd) = (hid.clone(), harness.name.clone(), command);
            acts.push(action_button(
                format!("hc-install-{hid}"),
                "Install in terminal",
                IconName::SquareTerminal,
                false,
                palette,
                picks(&view.state, move |s, _, cx| {
                    s.install_harness_in_terminal(t_id.clone(), t_name.clone(), t_cmd.clone(), cx);
                }),
            ));
        }
        let loc_id = hid.clone();
        acts.push(action_button(
            format!("hc-locate-{hid}"),
            "Locate…",
            IconName::FolderOpen,
            false,
            palette,
            cx.listener(move |this, _, window, cx| {
                this.open_add_harness_modal(
                    AddHarnessTab::Locate,
                    Some(loc_id.clone()),
                    window,
                    cx,
                );
            }),
        ));
    }

    let title = h_flex()
        .flex_1()
        .min_w(px(200.0))
        .gap(px(12.0))
        .child(harness_icon(harness, 18.0, &palette))
        .child(title_and_detail(
            harness.name.clone(),
            muted_text(px(12.0), harness.description.clone(), palette).truncate(),
            palette,
        ));
    let cmd_strip = cmd.map(|command| {
        let (r_id, r_name, r_cmd) = (hid.clone(), harness.name.clone(), command.clone());
        let run = action_button(
            format!("hc-inline-run-install-{hid}"),
            "Install",
            IconName::SquareTerminal,
            false,
            palette,
            picks(&view.state, move |s, _, cx| {
                s.install_harness_in_terminal(r_id.clone(), r_name.clone(), r_cmd.clone(), cx);
            }),
        );
        let copy = copy_button(
            format!("hc-inline-copy-install-{hid}"),
            "Copy",
            command.clone(),
            "Copied install command.",
            palette,
            cx,
        );
        h_flex()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(palette.well())
            .border_1()
            .border_color(palette.hairline)
            .justify_between()
            .gap_2()
            .child(
                muted_text(px(11.5), command, palette)
                    .font_family(mono.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(buttons([run, copy]))
    });
    card_row()
        .gap(px(8.0))
        .child(split_row(title, buttons(acts)))
        .children(cmd_strip)
        .when_some(progress, |row, p| {
            row.child(render_install_status_tail(p, palette, mono))
        })
}

//! Composer footer Device picker (`Run thread on`) and shared footer-popover header helper.

use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::HostId;
use sage_workbench_store::DevicePreferences;

use super::ComposerView;
use super::popovers::{name_and_detail, picker_row};
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::state::{SettingsSection, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, MenuRow, Named as _, REMOTE_COMPUTER_ICON, SavedComputer, ghost_icon_button,
    host_icon_for, menu_separator, menu_width, picks, saved_computers, tinted_icon, words,
};

fn os_platform_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

pub(super) fn popover_header(
    title: &'static str,
    close_id: String,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    h_flex()
        .h(px(30.0))
        .pl(px(8.0))
        .pr(px(2.0))
        .items_center()
        .justify_between()
        .child(words(12.0, palette.text_muted, title).font_medium())
        .child(
            ghost_icon_button(close_id, IconName::Close, "Close")
                .on_click(picks(composer, ComposerView::close_popover)),
        )
}

pub(super) fn render_device_popover(
    workbench: &WorkbenchState,
    prefs: &DevicePreferences,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let active_host = workbench.active_host_id();
    let local_name = prefs.local_device_name.clone();
    let local_sub = format!("This device · {}", os_platform_label());
    let remote_rows = saved_computers(workbench, palette);

    let mut pop = popover_surface(palette)
        .w(px(menu_width(286.0)))
        .max_w_full()
        .gap(px(2.0))
        .child(popover_header(
            "Run thread on",
            format!("dev-close-{slot_tag}"),
            palette,
            composer,
        ))
        .child(
            picker_row(format!("dev-local-{slot_tag}"), palette)
                .menu_stop(local_name.clone(), palette)
                .h(px(40.0))
                .px(px(8.0))
                .when(active_host.is_local(), |row| row.bg(palette.row_selected))
                .on_click(picks(composer, |c, win, cx| {
                    c.close_popover(win, cx);
                    c.state.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
                }))
                .child(tinted_icon(
                    host_icon_for(&HostId::Local),
                    15.0,
                    palette.text_primary,
                ))
                .child(name_and_detail(
                    local_name.clone(),
                    Some(local_sub),
                    active_host.is_local(),
                    palette,
                ))
                .when(active_host.is_local(), |row| {
                    row.child(tinted_icon(IconName::Check, 14.0, palette.accent))
                }),
        )
        .child(
            words(10.5, palette.text_dim, "Remote hosts")
                .px(px(8.0))
                .pt(px(6.0))
                .pb(px(2.0)),
        );

    if remote_rows.is_empty() {
        pop = pop.child(
            words(11.5, palette.text_muted, "No remote hosts saved")
                .px(px(8.0))
                .py(px(6.0)),
        );
    } else {
        for SavedComputer {
            host_id,
            saved_id,
            name,
            detail,
            status,
        } in remote_rows
        {
            let selected = host_id == Some(active_host);
            let mark = status.mark(format!("dev-status-{slot_tag}-{saved_id}"));
            pop =
                pop.child(
                    picker_row(format!("dev-remote-{slot_tag}-{saved_id}"), palette)
                        .menu_stop(name.clone(), palette)
                        .h(px(38.0))
                        .px(px(8.0))
                        .when(selected, |row| row.bg(palette.row_selected))
                        .on_click(picks(composer, move |c, win, cx| {
                            c.close_popover(win, cx);
                            c.state.update(cx, |s, cx| {
                                s.select_or_connect_saved_host(saved_id.clone(), cx);
                            });
                        }))
                        .child(tinted_icon(REMOTE_COMPUTER_ICON, 14.0, palette.text_muted))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(h_flex().gap(px(6.0)).items_center().child(mark).child(
                                    words(12.0, palette.text_body, name).min_w_0().truncate(),
                                ))
                                .child(words(10.5, palette.text_dim, detail).truncate()),
                        )
                        .when(selected, |row| {
                            row.child(tinted_icon(IconName::Check, 14.0, palette.accent))
                        }),
                );
        }
    }

    pop.child(menu_separator(palette))
        .child(
            MenuRow::new(format!("dev-rename-{slot_tag}"), "Rename this device…")
                .icon(AssetIcon::Pencil)
                .on_pick(palette, composer, |c, _, cx| {
                    c.open_settings(SettingsSection::Appearance, cx);
                })
                .keyboard_stop(palette)
                .child(words(11.0, palette.text_muted, local_name).flex_shrink_0()),
        )
        .child(
            MenuRow::new(format!("dev-add-host-{slot_tag}"), "Add a host…")
                .icon(IconName::Plus)
                .on_pick(palette, composer, |c, _, cx| {
                    c.close_popover_silent(cx);
                    c.state
                        .update(cx, |s, cx| s.open_add_remote_host_settings(cx));
                })
                .keyboard_stop(palette),
        )
        .child(
            MenuRow::new(format!("dev-manage-hosts-{slot_tag}"), "Manage hosts…")
                .icon(IconName::Settings)
                .on_pick(palette, composer, |c, _, cx| {
                    c.close_popover_silent(cx);
                    c.state.update(cx, |s, cx| {
                        s.open_settings_section(SettingsSection::RemoteHosts, cx);
                    });
                })
                .keyboard_stop(palette),
        )
        .into_any_element()
}

/// Renders the `@` mention empty prompt when no project is attached, offering a direct
/// `"Choose project"` button instead of `"No matching workspace files."`.
pub(super) fn render_mention_no_project_row(
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let btn_hover = if palette.is_dark {
        palette.row_selected
    } else {
        palette.row_hover
    };
    h_flex()
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(10.0))
        .items_center()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ui_px(12.0))
                .text_color(palette.text_muted)
                .child("Choose a project to mention files."),
        )
        .child(
            words(11.5, palette.text_primary, "Choose project")
                .named(format!("mention-pick-proj-{slot_tag}"))
                .flex_shrink_0()
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .bg(palette.fill_soft)
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(btn_hover))
                .font_medium()
                .on_click(picks(composer, |c, window, cx| {
                    c.toggle_popover(super::ComposerPopover::Project, window, cx);
                })),
        )
        .into_any_element()
}

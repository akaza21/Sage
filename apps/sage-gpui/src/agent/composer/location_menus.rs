//! Composer footer Device picker (`Run thread on`) and shared footer-popover header helper.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::DevicePreferences;

use super::ComposerView;
use super::popovers::{name_and_detail, picker_row};
use crate::popover::popover_surface;
use crate::state::SettingsSection;
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, MenuRow, ghost_icon_button, picks};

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
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .child(title),
        )
        .child(
            ghost_icon_button(close_id, IconName::Close, "Close")
                .on_click(picks(composer, ComposerView::close_popover)),
        )
}

fn remote_row(name: &str, sub: &str, palette: &SagePalette) -> impl IntoElement {
    h_flex()
        .h(px(36.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .opacity(0.68)
        .child(
            Icon::new(AssetIcon::Cpu)
                .size(px(14.0))
                .text_color(palette.text_muted),
        )
        .child(name_and_detail(
            name.to_owned(),
            Some(sub.to_owned()),
            false,
            palette,
        ))
        .child(
            div()
                .px(px(5.0))
                .h(px(17.0))
                .rounded(px(4.0))
                .bg(palette.row_hover)
                .flex()
                .items_center()
                .text_size(px(10.0))
                .text_color(palette.text_dim)
                .child("Soon"),
        )
}

pub(super) fn render_device_popover(
    prefs: &DevicePreferences,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let local_name = prefs.local_device_name.clone();
    let local_sub = format!("This computer · {}", os_platform_label());

    let mut pop = popover_surface(palette)
        .w(px(286.0))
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
                .bg(palette.row_selected)
                .on_click(picks(composer, ComposerView::close_popover))
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .size(px(15.0))
                        .text_color(palette.text_primary),
                )
                .child(name_and_detail(
                    local_name.clone(),
                    Some(local_sub),
                    true,
                    palette,
                ))
                .child(
                    Icon::new(IconName::Check)
                        .size(px(14.0))
                        .text_color(palette.accent),
                ),
        )
        .child(
            div()
                .px(px(8.0))
                .pt(px(6.0))
                .pb(px(2.0))
                .text_size(px(10.5))
                .text_color(palette.text_dim)
                .child("Remote devices · Support planned"),
        );

    if prefs.remote_devices.is_empty() {
        let sub = "SSH · Support planned";
        pop = pop.child(remote_row("Remote workstation", sub, palette));
    }
    pop = pop.children(prefs.remote_devices.iter().map(|device| {
        let address = device.address.as_deref();
        let sub = address.unwrap_or("Remote host · Planned");
        remote_row(&device.name, sub, palette)
    }));

    pop.child(crate::ui::menu_separator(palette))
        .child(
            MenuRow::new(format!("dev-rename-{slot_tag}"), "Rename this device")
                .icon(AssetIcon::Pencil)
                .on_pick(palette, composer, |c, _, cx| {
                    c.open_settings(SettingsSection::Appearance, cx);
                })
                .keyboard_stop(palette)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child(local_name),
                ),
        )
        .child(
            h_flex()
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .child(
                    Icon::new(IconName::Plus)
                        .size(px(13.0))
                        .text_color(palette.text_dim),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.0))
                        .text_color(palette.text_dim)
                        .child("Link remote device…"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(palette.text_dim)
                        .child("Later"),
                ),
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
                .text_xs()
                .text_color(palette.text_muted)
                .child("Choose a project to mention files."),
        )
        .child(
            div()
                .id(SharedString::from(format!("mention-pick-proj-{slot_tag}")))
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
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .on_click(picks(composer, |c, window, cx| {
                    c.toggle_popover(super::ComposerPopover::Project, window, cx);
                }))
                .child("Choose project"),
        )
        .into_any_element()
}

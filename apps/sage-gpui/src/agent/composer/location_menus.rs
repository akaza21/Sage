//! Composer footer Device picker (`Run thread on`) and shared footer-popover header helper.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::DevicePreferences;

use super::ComposerView;
use crate::popover::popover_surface;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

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
    let close_c = composer.clone();
    let hover = palette.row_hover;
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
            h_flex()
                .id(SharedString::from(close_id))
                .size(px(24.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .menu_stop("Close", palette)
                .on_click(move |_, win, cx| {
                    close_c.update(cx, |c, cx| c.close_popover(win, cx));
                })
                .child(
                    Icon::new(IconName::Close)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                ),
        )
}

fn remote_row(name: String, sub: String, palette: &SagePalette) -> impl IntoElement {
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
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .truncate()
                        .child(name),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(palette.text_dim)
                        .truncate()
                        .child(sub),
                ),
        )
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
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let local_name = prefs.local_device_name.clone();
    let local_sub = format!("This computer · {}", os_platform_label());
    let (close_c, rename_c, rename_st) = (composer.clone(), composer.clone(), state.clone());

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
            h_flex()
                .id(SharedString::from(format!("dev-local-{slot_tag}")))
                .h(px(40.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.row_selected)
                .cursor_pointer()
                .menu_stop(local_name.clone(), palette)
                .on_click(move |_, win, cx| {
                    close_c.update(cx, |c, cx| c.close_popover(win, cx));
                })
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .size(px(15.0))
                        .text_color(palette.text_primary),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(local_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette.text_dim)
                                .truncate()
                                .child(local_sub),
                        ),
                )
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
        pop = pop.child(remote_row(
            "Remote workstation".to_owned(),
            "SSH · Support planned".to_owned(),
            palette,
        ));
    } else {
        for dev in &prefs.remote_devices {
            pop = pop.child(remote_row(
                dev.name.clone(),
                dev.address
                    .as_deref()
                    .unwrap_or("Remote host · Planned")
                    .to_owned(),
                palette,
            ));
        }
    }

    pop.child(crate::ui::menu_separator(palette))
        .child(
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("dev-rename-{slot_tag}")),
                palette,
            )
            .menu_stop("Rename this device", palette)
            .on_click(move |_, _, cx| {
                rename_c.update(cx, |c, cx| c.close_popover_silent(cx));
                rename_st.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Appearance, cx);
                });
            })
            .child(
                Icon::new(AssetIcon::Pencil)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child("Rename this device"),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_dim)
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
    let pick_c = composer.clone();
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
                .on_click(move |_, win, cx| {
                    pick_c.update(cx, |c, cx| {
                        c.toggle_popover(super::ComposerPopover::Project, win, cx);
                    });
                })
                .child("Choose project"),
        )
        .into_any_element()
}

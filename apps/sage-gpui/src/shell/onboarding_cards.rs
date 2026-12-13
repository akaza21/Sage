//! Pure leaf harness readiness cards and pill buttons for the first-run Setup Wizard.

use gpui::{
    AnyElement, ClipboardItem, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessUnavailableReason};
use sage_workbench_store::NewChatDefaults;

use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) fn render_harness_row(
    harness: &HarnessDefinition,
    is_default: bool,
    palette: SagePalette,
    mono: &SharedString,
    state: &Entity<WorkbenchState>,
) -> AnyElement {
    let dot = brand_color(harness.brand, palette);
    let hid = harness.id.clone();
    let is_ready = harness.install_state == "available";
    let is_detecting = harness.install_state == "detecting" || harness.version_checking;
    let is_not_installed = harness.install_state == "notInstalled";
    let is_version_old = matches!(
        harness.unavailable_reason,
        Some(HarnessUnavailableReason::VersionTooOld)
    );
    let (badge, bg, fg) = if is_detecting {
        ("Detecting…", palette.row_selected, palette.warning)
    } else if is_ready {
        ("Ready", palette.diff_add_bg, palette.success)
    } else if is_not_installed {
        ("Not installed", palette.row_selected, palette.text_muted)
    } else if is_version_old {
        ("Update required", palette.danger_surface, palette.danger)
    } else {
        ("Needs setup", palette.danger_surface, palette.danger)
    };
    let subtitle = harness
        .resolved_path
        .clone()
        .or_else(|| harness.install_command.clone())
        .unwrap_or_else(|| harness.description.clone());

    h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2p5()
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(if is_default {
            palette.accent
        } else {
            palette.hairline
        })
        .child(
            h_flex()
                .items_center()
                .gap_2p5()
                .flex_1()
                .min_w_0()
                .child(harness_brand_icon(harness.brand, 18.0, dot))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(palette.text_primary)
                                        .child(harness.name.clone()),
                                )
                                .when_some(harness.version.clone(), |el, ver| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .font_family(mono.clone())
                                            .text_color(palette.text_muted)
                                            .child(format!("v{ver}")),
                                    )
                                })
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(bg)
                                        .text_xs()
                                        .text_color(fg)
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(palette.text_muted)
                                .truncate()
                                .child(subtitle),
                        ),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .when(is_ready, |row| {
                    let use_id = hid.clone();
                    let st = state.clone();
                    row.child(pill_btn(
                        format!("onboard-use-{hid}"),
                        if is_default { "Default" } else { "Use" },
                        if is_default {
                            Some(IconName::Check)
                        } else {
                            None
                        },
                        is_default,
                        palette,
                        move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                let _ =
                                    s.runtime.settings().set_new_chat_defaults(NewChatDefaults {
                                        harness_id: Some(use_id.clone()),
                                        model_id: None,
                                        effort: s.selected_effort.clone(),
                                    });
                                let chat_key = s.active_chat_key();
                                s.select_harness_for_chat(&chat_key, use_id.clone(), cx);
                            });
                        },
                    ))
                })
                .when(
                    !is_not_installed && !is_version_old && harness.sign_in.is_some(),
                    |row| {
                        let sign_id = hid.clone();
                        let st = state.clone();
                        row.child(pill_btn(
                            format!("onboard-signin-{hid}"),
                            "Sign in",
                            Some(IconName::SquareTerminal),
                            false,
                            palette,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.complete_onboarding(cx);
                                    s.start_harness_sign_in_async(sign_id.clone(), cx);
                                });
                            },
                        ))
                    },
                )
                .when(is_not_installed, |row| {
                    let install_cmd = harness.install_command.clone();
                    let loc_st = state.clone();
                    row.when_some(install_cmd, |r, cmd| {
                        let copy_st = state.clone();
                        r.child(pill_btn(
                            format!("onboard-copy-{hid}"),
                            "Copy install",
                            Some(IconName::Copy),
                            false,
                            palette,
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                                copy_st.update(cx, |s, cx| {
                                    s.push_toast("Copied install command.", false);
                                    cx.notify();
                                });
                            },
                        ))
                    })
                    .child(pill_btn(
                        format!("onboard-locate-{hid}"),
                        "Locate…",
                        Some(IconName::FolderOpen),
                        false,
                        palette,
                        move |_, _, cx| {
                            loc_st.update(cx, |s, cx| {
                                s.complete_onboarding(cx);
                                s.open_settings_section(SettingsSection::Harnesses, cx);
                            });
                        },
                    ))
                }),
        )
        .into_any_element()
}

pub(super) fn pill_btn(
    id: impl Into<SharedString>,
    label: &'static str,
    icon: Option<IconName>,
    primary: bool,
    palette: SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let fg = if primary {
        palette.text_inverse
    } else {
        palette.text_primary
    };
    h_flex()
        .id(id.into())
        .h(px(28.0))
        .px_2p5()
        .gap(px(5.0))
        .items_center()
        .rounded(px(8.0))
        .text_xs()
        .font_medium()
        .text_color(fg)
        .cursor_pointer()
        .when(primary, |el| {
            el.bg(palette.accent)
                .hover(move |s| s.bg(palette.accent_hover))
        })
        .when(!primary, |el| {
            el.bg(palette.row_selected)
                .border_1()
                .border_color(palette.hairline_strong)
                .hover(move |s| s.bg(palette.fill_soft))
        })
        .on_click(on_click)
        .when_some(icon, |el, ic| {
            el.child(Icon::new(ic).xsmall().text_color(fg))
        })
        .child(label)
        .into_any_element()
}

fn brand_color(brand: Option<HarnessBrand>, palette: SagePalette) -> gpui::Hsla {
    match brand {
        Some(HarnessBrand::Claude) => palette.brand_claude,
        Some(HarnessBrand::Codex) => palette.brand_codex,
        Some(HarnessBrand::Antigravity) => palette.brand_antigravity,
        Some(HarnessBrand::Pi) => palette.brand_pi,
        Some(HarnessBrand::OpenCode) => palette.accent,
        None => palette.text_muted,
    }
}

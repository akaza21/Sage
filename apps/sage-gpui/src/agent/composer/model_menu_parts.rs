//! Empty-state readiness actions and effort/manage footer bars for the cascading model menu.

use gpui::{
    AnyElement, ClipboardItem, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessDefinition;

use super::model_flyouts::{cap_effort, menu_row_hover};
use super::{ComposerView, ModelFlyout};
use crate::popover::popover_menu_row_shell;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn render_model_empty_state(
    selected_harness: Option<&HarnessDefinition>,
    models_loading: bool,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = menu_row_hover(palette);
    let harness_full = selected_harness.map_or("Harness", |h| h.name.as_str());
    let hid_cur = selected_harness.map_or("", |h| h.id.as_str());
    let install_state = selected_harness
        .map(|h| h.install_state.as_str())
        .unwrap_or("notInstalled");
    let is_checking = models_loading || install_state == "detecting";
    let empty_msg = if is_checking {
        format!("Checking {harness_full}…")
    } else if install_state == "notInstalled" {
        format!("{harness_full} CLI is not installed on this machine.")
    } else {
        selected_harness
            .and_then(|h| h.sign_in.as_ref())
            .map(|si| match (si.command.trim(), si.hint.trim()) {
                ("", "") => "Harness uses its default model.".to_owned(),
                (cmd, "") => format!("Run `{cmd}` to sign in."),
                ("", hint) => hint.to_owned(),
                (cmd, hint) => format!("Run `{cmd}`. {hint}"),
            })
            .unwrap_or_else(|| "Harness uses its default model.".to_owned())
    };

    let mut box_el = v_flex().child(if is_checking {
        h_flex()
            .px(px(8.0))
            .py(px(6.0))
            .gap(px(6.0))
            .items_center()
            .child(crate::loading::render_spinner(
                SharedString::from(format!("model-check-spinner-{slot_tag}")),
                crate::loading::SpinnerSize::Xs,
                palette.text_muted,
                true,
            ))
            .child(
                div()
                    .text_size(px(12.0))
                    .whitespace_normal()
                    .text_color(palette.text_muted)
                    .child(empty_msg),
            )
            .into_any_element()
    } else {
        div()
            .px(px(8.0))
            .py(px(6.0))
            .text_size(px(12.0))
            .whitespace_normal()
            .text_color(palette.text_muted)
            .child(empty_msg)
            .into_any_element()
    });
    if install_state == "notInstalled" {
        let install_cmd = selected_harness.and_then(|h| h.install_command.clone());
        let (loc_c, loc_hid, loc_name) = (
            composer.clone(),
            hid_cur.to_owned(),
            harness_full.to_owned(),
        );
        box_el = box_el.child(
            h_flex()
                .px(px(8.0))
                .pb(px(4.0))
                .gap(px(6.0))
                .flex_wrap()
                .when_some(install_cmd, |row, cmd| {
                    let copy_st = state.clone();
                    row.child(
                        div()
                            .id(SharedString::from(format!("m-copy-inst-{slot_tag}")))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(palette.fill_soft)
                            .text_size(px(11.0))
                            .text_color(palette.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                                copy_st.update(cx, |s, cx| {
                                    s.push_toast("Copied install command.", false);
                                    cx.notify();
                                });
                            })
                            .child("Copy install"),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("m-locate-{slot_tag}")))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(palette.fill_soft)
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, win, cx| {
                            let (hid, name) = (loc_hid.clone(), loc_name.clone());
                            loc_c.update(cx, |c, cx| c.locate_harness_binary(hid, name, win, cx));
                        })
                        .child("Locate binary…"),
                ),
        );
    } else if !models_loading
        && install_state != "detecting"
        && selected_harness.is_some_and(|h| h.sign_in.is_some())
    {
        let (sign_st, sign_c, sign_hid) = (state.clone(), composer.clone(), hid_cur.to_owned());
        box_el = box_el.child(
            h_flex().px(px(8.0)).pb(px(4.0)).child(
                div()
                    .id(SharedString::from(format!("m-signin-{slot_tag}")))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(palette.accent)
                    .text_size(px(11.5))
                    .text_color(palette.text_inverse)
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.accent_hover))
                    .on_click(move |_, _, cx| {
                        sign_c.update(cx, |c, cx| c.close_popover_silent(cx));
                        sign_st.update(cx, |s, cx| {
                            s.start_harness_sign_in_async(sign_hid.clone(), cx);
                        });
                    })
                    .child("Sign in"),
            ),
        );
    }
    box_el.into_any_element()
}

pub(super) fn render_effort_bar(
    supports_effort: bool,
    effort_open: bool,
    effort_label: String,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (eff_hover_c, eff_click_c) = (composer.clone(), composer.clone());
    div()
        .p(px(6.0))
        .border_t_1()
        .border_color(palette.hairline)
        .child(
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("m-effort-row-{slot_tag}")),
                palette,
            )
            .rounded(px(8.0))
            .when(effort_open, |d| d.bg(palette.row_selected))
            .when(!supports_effort, |d| d.cursor_default())
            .when(supports_effort, |d| {
                d.on_hover(move |&entered, _, cx| {
                    if entered {
                        eff_hover_c.update(cx, |c, cx| {
                            c.set_model_flyout(ModelFlyout::Effort, true, cx)
                        });
                    }
                })
                .on_click(move |_, _, cx| {
                    eff_click_c.update(cx, |c, cx| {
                        let next = if !c.flyout_from_hover && c.model_flyout == ModelFlyout::Effort
                        {
                            ModelFlyout::None
                        } else {
                            ModelFlyout::Effort
                        };
                        c.set_model_flyout(next, false, cx);
                    });
                })
            })
            .child(div().w(px(14.0)).flex_shrink_0())
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .text_color(if supports_effort {
                        palette.text_primary
                    } else {
                        palette.text_dim
                    })
                    .child("Effort"),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(effort_label),
            )
            .when(supports_effort, |d| {
                d.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.0))
                        .text_color(palette.text_dim),
                )
            }),
        )
        .into_any_element()
}

pub(super) fn render_manage_bar(
    hid_cur: &str,
    close_flyout_on_hover: bool,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = menu_row_hover(palette);
    let (manage_st, manage_c, refresh_st, close_fly_c) = (
        state.clone(),
        composer.clone(),
        state.clone(),
        composer.clone(),
    );
    let ref_hid = hid_cur.to_owned();
    h_flex()
        .id(SharedString::from(format!("m-manage-bar-{slot_tag}")))
        .p(px(6.0))
        .gap(px(4.0))
        .items_center()
        .border_t_1()
        .border_color(palette.hairline)
        .on_hover(move |&entered, _, cx| {
            if entered && close_flyout_on_hover {
                close_fly_c.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
            }
        })
        .child(
            h_flex()
                .id(SharedString::from(format!("m-manage-{slot_tag}")))
                .flex_1()
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    manage_c.update(cx, |c, cx| c.close_popover_silent(cx));
                    manage_st.update(cx, |s, cx| {
                        s.open_settings_section(SettingsSection::Harnesses, cx);
                    });
                })
                .child(div().w(px(14.0)).flex_shrink_0())
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Manage harnesses…"),
                ),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("m-refresh-{slot_tag}")))
                .size(px(26.0))
                .rounded(px(7.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let ref_hid = ref_hid.clone();
                    refresh_st.update(cx, |s, cx| {
                        s.runtime.spawn_refresh_harnesses_and_caches();
                        if !ref_hid.is_empty() {
                            s.request_harness_models_async(ref_hid, cx);
                        }
                        let id = s.push_progress_toast("Refreshing harnesses…", cx);
                        s.harness_refresh_toast_id = Some(id);
                    });
                })
                .child(
                    Icon::new(AssetIcon::RefreshCw)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                ),
        )
        .into_any_element()
}

pub(super) fn render_effort_card(
    effort_levels: &[String],
    selected_effort: Option<&str>,
    chat_key: &str,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
    let mut card = v_flex()
        .w(px(148.0))
        .p(px(5.0))
        .gap(px(1.0))
        .bg(palette.popover)
        .rounded(px(12.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    for opt in std::iter::once(None).chain(effort_levels.iter().map(Some)) {
        let on = selected_effort == opt.map(String::as_str);
        let id = opt.map_or_else(
            || format!("m-eff-def-{slot_tag}"),
            |lv| format!("m-eff-{slot_tag}-{lv}"),
        );
        let label = opt.map_or_else(|| "Default".to_owned(), |lv| cap_effort(lv));
        let (st, comp, next_eff, ckey) = (
            state.clone(),
            composer.clone(),
            opt.cloned(),
            chat_key.to_owned(),
        );
        card = card.child(
            popover_menu_row_shell(SharedString::from(id), palette)
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.select_effort_for_chat(&ckey, next_eff.clone(), cx)
                    });
                    comp.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
                })
                .child(
                    h_flex()
                        .w(px(14.0))
                        .justify_center()
                        .flex_shrink_0()
                        .when(on, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(px(13.0))
                                    .text_color(palette.text_primary),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(if on {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
                        .child(label),
                ),
        );
    }
    card
}

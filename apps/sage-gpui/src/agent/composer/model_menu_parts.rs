//! Empty-state readiness actions and effort/manage footer bars for the cascading model menu.

use gpui::{
    AnyElement, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Toggled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessDefinition;

use super::model_flyouts::{cap_effort, menu_row_hover};
use super::model_menu::{EFFORT_LEVELS_ORDER, EFFORT_ORDER, MANAGE_ORDER};
use super::{ComposerView, ModelFlyout};
use crate::popover::popover_menu_row_shell;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, copy_and_toast};

pub(super) fn render_model_empty_state(
    selected_harness: Option<&HarnessDefinition>,
    models_loading: bool,
    slot_tag: &str,
    can_pick_for_chat: Option<&str>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = menu_row_hover(palette);
    let harness_full = selected_harness.map_or("Harness", |h| h.name.as_str());
    let hid_cur = selected_harness.map_or("", |h| h.id.as_str());
    let empty_state =
        crate::settings::ModelMenuEmptyState::classify(selected_harness, models_loading);
    let is_checking = empty_state == crate::settings::ModelMenuEmptyState::Checking;
    let empty_msg = empty_state.message(harness_full);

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
    if empty_state == crate::settings::ModelMenuEmptyState::NotInstalled {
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
                            .menu_stop("Copy install", palette)
                            .on_click(move |_, _, cx| {
                                copy_and_toast(
                                    &copy_st,
                                    cmd.clone(),
                                    "Copied install command.",
                                    cx,
                                );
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
                        .menu_stop("Locate binary…", palette)
                        .on_click(move |_, win, cx| {
                            let (hid, name) = (loc_hid.clone(), loc_name.clone());
                            loc_c.update(cx, |c, cx| c.locate_harness_binary(hid, name, win, cx));
                        })
                        .child("Locate binary…"),
                ),
        );
    } else if empty_state == crate::settings::ModelMenuEmptyState::NeedsSignIn {
        let (sign_st, sign_c, sign_hid) = (state.clone(), composer.clone(), hid_cur.to_owned());
        box_el = box_el.child(
            empty_state_button(
                format!("m-signin-{slot_tag}"),
                "Sign in".to_owned(),
                palette,
            )
            .on_click(move |_, _, cx| {
                sign_c.update(cx, |c, cx| c.close_popover_silent(cx));
                sign_st.update(cx, |s, cx| {
                    s.start_harness_sign_in_async(sign_hid.clone(), cx);
                });
            }),
        );
    } else if empty_state == crate::settings::ModelMenuEmptyState::DefaultModel
        && let Some(chat_key) = can_pick_for_chat
    {
        let (composer, chat_key) = (composer.clone(), chat_key.to_owned());
        let label = format!("Use {harness_full}");
        box_el = box_el.child(
            empty_state_button(format!("m-use-{slot_tag}"), label, palette).on_click(
                move |_, window, cx| {
                    composer.update(cx, |c, cx| {
                        c.commit_browsed_harness(&chat_key, cx);
                        c.close_popover(window, cx);
                    });
                },
            ),
        );
    }
    box_el.into_any_element()
}

fn empty_state_button(id: String, label: String, palette: &SagePalette) -> Stateful<Div> {
    let hover = palette.accent_hover;
    div()
        .id(SharedString::from(id))
        .mx(px(8.0))
        .mb(px(4.0))
        .self_start()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(palette.accent)
        .text_size(px(11.5))
        .text_color(palette.text_inverse)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .menu_stop(label.clone(), palette)
        .child(label)
}

pub(super) fn render_effort_bar(
    supports_effort: bool,
    hover_opens: bool,
    effort_open: bool,
    effort_label: String,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (eff_hover_c, eff_click_c) = (composer.clone(), composer.clone());
    let dbg_row = format!("m-effort-row-{slot_tag}");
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
            .debug_selector(move || dbg_row.clone())
            .when(supports_effort && hover_opens, |d| {
                d.on_hover(move |&entered, _, cx| {
                    if entered {
                        eff_hover_c.update(cx, |c, cx| {
                            c.set_model_flyout(ModelFlyout::Effort, true, cx)
                        });
                    }
                })
            })
            .when(supports_effort, |d| {
                d.menu_stop(format!("Effort: {effort_label}"), palette)
                    .aria_expanded(effort_open)
                    .tab_index(EFFORT_ORDER)
                    .on_click(move |_, _, cx| {
                        eff_click_c.update(cx, |c, cx| {
                            let next =
                                if !c.flyout_from_hover && c.model_flyout == ModelFlyout::Effort {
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
                .menu_stop("Manage harnesses", palette)
                .tab_index(MANAGE_ORDER)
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
                .menu_stop("Refresh harnesses", palette)
                .tab_index(MANAGE_ORDER)
                .on_click(move |_, _, cx| {
                    let ref_hid = ref_hid.clone();
                    refresh_st.update(cx, |s, cx| {
                        s.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
                        if !ref_hid.is_empty() {
                            s.request_harness_models_async(ref_hid, cx);
                        }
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

/// Effort option rows (`Default` + each harness-listed level), shared by the wide `Effort`
/// flyout card and the narrow picker's in-place `Effort` drill-down.
pub(super) fn render_effort_rows(
    effort_levels: &[String],
    selected_effort: Option<&str>,
    chat_key: &str,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> Vec<AnyElement> {
    let mut rows = Vec::with_capacity(effort_levels.len() + 1);
    for opt in std::iter::once(None).chain(effort_levels.iter().map(Some)) {
        let on = selected_effort == opt.map(String::as_str);
        let id = opt.map_or_else(
            || format!("m-eff-def-{slot_tag}"),
            |lv| format!("m-eff-{slot_tag}-{lv}"),
        );
        let label = opt.map_or_else(|| "Default".to_owned(), |lv| cap_effort(lv));
        let (comp, next_eff, ckey) = (composer.clone(), opt.cloned(), chat_key.to_owned());
        let dbg = id.clone();
        rows.push(
            popover_menu_row_shell(SharedString::from(id), palette)
                .debug_selector(move || dbg.clone())
                .menu_stop(label.clone(), palette)
                .role(Role::MenuItemRadio)
                .aria_toggled(Toggled::from(on))
                .tab_index(EFFORT_LEVELS_ORDER)
                .on_click(move |_, _, cx| {
                    comp.update(cx, |c, cx| {
                        c.commit_effort_selection(&ckey, next_eff.clone(), cx)
                    });
                })
                .when(on, |d| d.bg(palette.row_selected))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(if on {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
                        .child(label),
                )
                .when(on, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .text_color(palette.text_muted),
                    )
                })
                .into_any_element(),
        );
    }
    rows
}

pub(super) fn render_effort_card(rows: Vec<AnyElement>, palette: &SagePalette) -> Div {
    v_flex()
        .w(px(148.0))
        .p(px(5.0))
        .gap(px(1.0))
        .bg(palette.popover)
        .rounded(px(12.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(rows)
}

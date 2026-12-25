//! Composer popovers (`+` menu and Access mode with FullAccess confirmation)
//! plus shared popover shell helpers.

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Toggled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::HarnessBrand;

use super::ComposerView;
use super::pill::access_mode_icon;
use crate::popover::popover_surface;
use crate::state::{RightPaneLens, SettingsSection, WorkbenchState, access_mode_to_key};
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::{KeyboardStop as _, switch_track};

pub(super) fn section_head(label: &'static str, palette: &SagePalette) -> impl IntoElement {
    div()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_end()
        .pb(px(3.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_muted)
        .child(label)
}

pub(super) struct PlusMenuProps<'a> {
    pub harness_name: &'a str,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub access_label: &'a str,
    pub plan_mode: bool,
    pub slot_tag: &'a str,
}

pub(super) fn render_plus_popover(
    props: &PlusMenuProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let slot_tag = props.slot_tag;
    let (attach_c, plan_c, chg_c, set_c) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
    );
    let (chg_st, set_st) = (state.clone(), state.clone());
    let row = |id: String, icon: IconName, title: &'static str, desc: &'static str| {
        h_flex()
            .id(SharedString::from(id))
            .px(px(10.0))
            .py(px(6.0))
            .gap(px(10.0))
            .items_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .menu_stop(title, palette)
            .child(
                Icon::new(icon)
                    .size(px(14.0))
                    .text_color(palette.text_secondary),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette.text_muted)
                            .child(desc),
                    ),
            )
    };
    let footer = format!("{} · {}", props.harness_name, props.access_label);

    popover_surface(palette)
        .w(px(280.0))
        .child(section_head("Add to message", palette))
        .child(
            row(
                format!("plus-attach-{slot_tag}"),
                IconName::FolderOpen,
                "Attach files",
                "Code, images, or logs",
            )
            .on_click(move |_, win, cx| attach_c.update(cx, |c, cx| c.pick_attachment(win, cx))),
        )
        .child(section_head("Model and access", palette))
        .child(
            row(
                format!("plus-plan-{slot_tag}"),
                IconName::FileText,
                "Plan mode",
                "Plan first, ask before editing",
            )
            .role(Role::MenuItemCheckBox)
            .aria_toggled(Toggled::from(props.plan_mode))
            .child(switch_track(
                format!("plus-plan-switch-{slot_tag}"),
                props.plan_mode,
                *palette,
            ))
            .on_click(move |_, win, cx| plan_c.update(cx, |c, cx| c.toggle_plan_mode(win, cx))),
        )
        .child(section_head("Tools", palette))
        .child(
            row(
                format!("plus-chg-{slot_tag}"),
                IconName::Eye,
                "Workspace changes",
                "Open Changes",
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_muted),
            )
            .on_click(move |_, win, cx| {
                chg_st.update(cx, |s, cx| {
                    s.open_right_pane_lens(RightPaneLens::Changes, cx);
                });
                chg_c.update(cx, |c, cx| c.close_popover(win, cx));
            }),
        )
        .child(
            row(
                format!("plus-set-{slot_tag}"),
                IconName::Settings,
                "Manage harnesses",
                "Install, models & defaults",
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_muted),
            )
            .on_click(move |_, _, cx| {
                set_c.update(cx, |c, cx| c.close_popover_silent(cx));
                set_st.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Harnesses, cx);
                });
            }),
        )
        .child(crate::ui::menu_separator(palette))
        .child(
            h_flex()
                .h(px(26.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .child(harness_mark_tinted(
                    &sage_ui_model::HarnessMark::from_harness(
                        props.harness_brand,
                        props.harness_name,
                        None,
                    ),
                    12.0,
                    props.harness_dot,
                    palette,
                ))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(footer),
                ),
        )
        .into_any_element()
}

pub(super) struct AccessPopoverProps<'a> {
    pub harness_name: &'a str,
    pub current_mode: SessionAccessMode,
    pub admitted: &'a [AccessModeCapability],
    pub confirm_full_access: bool,
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
}

pub(super) fn render_access_popover(
    props: &AccessPopoverProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let AccessPopoverProps {
        harness_name,
        current_mode,
        admitted,
        confirm_full_access,
        chat_key,
        slot_tag,
    } = *props;
    let hover = palette.row_hover;
    if confirm_full_access {
        return super::queued::render_full_access_confirm(
            harness_name,
            chat_key,
            slot_tag,
            palette,
            state,
            composer,
        );
    }

    let mut pop = popover_surface(palette).w(px(360.0)).max_w_full().child(
        div()
            .px(px(10.0))
            .py(px(6.0))
            .whitespace_normal()
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .child(format!("How should {harness_name} actions be approved?")),
    );

    if admitted.is_empty() {
        return pop
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("Access mode is managed by this harness."),
            )
            .into_any_element();
    }

    for (idx, cap) in admitted.iter().enumerate() {
        let is_sel = cap.id == current_mode;
        let is_full = cap.id == SessionAccessMode::FullAccess;
        let cap_id = cap.id;
        let key = access_mode_to_key(cap_id);
        let st = state.clone();
        let comp = composer.clone();
        let ckey = chat_key.to_owned();
        if is_full && idx > 0 {
            pop = pop.child(crate::ui::menu_separator(palette));
        }
        pop = pop.child(
            h_flex()
                .id(SharedString::from(format!("acc-{slot_tag}-{key}")))
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(10.0))
                .items_start()
                .rounded(px(8.0))
                .cursor_pointer()
                .menu_stop(cap.label.clone(), palette)
                .role(Role::MenuItemRadio)
                .aria_toggled(Toggled::from(is_sel))
                .when(is_sel, |d| {
                    d.bg(if is_full {
                        palette.warning.opacity(0.12)
                    } else {
                        palette.fill_soft
                    })
                })
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    if is_full && !is_sel {
                        comp.update(cx, |c, cx| {
                            c.confirm_full_access = true;
                            cx.notify();
                        });
                        return;
                    }
                    st.update(cx, |s, cx| {
                        s.select_access_mode_for_chat(&ckey, Some(cap_id), cx);
                    });
                    comp.update(cx, |c, cx| {
                        c.access_change_notice = None;
                        c.close_popover(win, cx);
                    });
                })
                .child(
                    div().flex_shrink_0().pt(px(2.0)).child(
                        Icon::new(access_mode_icon(cap_id))
                            .size(px(14.0))
                            .text_color(if is_full {
                                palette.warning
                            } else if is_sel {
                                palette.accent
                            } else {
                                palette.text_muted
                            }),
                    ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_full {
                                    palette.warning
                                } else {
                                    palette.text_primary
                                })
                                .child(cap.label.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(11.5))
                                .line_height(px(16.0))
                                .text_color(palette.text_muted)
                                .child(cap.description.clone()),
                        ),
                )
                .when(is_sel, |row| {
                    row.child(
                        div().flex_shrink_0().pt(px(2.0)).child(
                            Icon::new(IconName::Check)
                                .size(px(12.0))
                                .text_color(if is_full {
                                    palette.warning
                                } else {
                                    palette.accent
                                }),
                        ),
                    )
                }),
        );
    }
    pop.into_any_element()
}

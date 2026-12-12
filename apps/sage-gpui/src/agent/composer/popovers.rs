//! Composer popovers (`+` menu and Access mode) plus shared popover chrome helpers.

use gpui::{
    AnyElement, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::HarnessBrand;

use super::ComposerView;
use crate::state::{RightPaneLens, WorkbenchState, access_mode_to_key};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) fn popover_shell(palette: &SagePalette) -> Div {
    v_flex()
        .p(px(6.0))
        .rounded(px(16.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) fn section_head(label: &'static str, palette: &SagePalette) -> impl IntoElement {
    div()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_end()
        .pb(px(3.0))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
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
    let attach_c = composer.clone();
    let plan_c = composer.clone();
    let chg_c = composer.clone();
    let set_c = composer.clone();
    let chg_st = state.clone();
    let set_st = state.clone();
    let row = |id: String, icon: IconName, title: &'static str, desc: &'static str| {
        h_flex()
            .id(SharedString::from(id))
            .h(px(32.0))
            .px(px(10.0))
            .gap(px(10.0))
            .items_center()
            .rounded(px(9.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(
                Icon::new(icon)
                    .size(px(14.0))
                    .text_color(palette.text_secondary),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_primary)
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(desc),
            )
    };
    let sw = h_flex()
        .w(px(26.0))
        .h(px(15.0))
        .px(px(2.0))
        .rounded_full()
        .items_center()
        .when(props.plan_mode, |d| d.justify_end().bg(palette.accent))
        .when(!props.plan_mode, |d| {
            d.justify_start().bg(palette.fill_soft)
        })
        .child(div().size(px(11.0)).rounded_full().bg(palette.text_primary));
    let footer = format!("{} · {}", props.harness_name, props.access_label);

    popover_shell(palette)
        .w_full()
        .child(section_head("Add", palette))
        .child(
            row(
                format!("plus-attach-{slot_tag}"),
                IconName::FolderOpen,
                "Files and folders",
                "Attach code, logs, or notes",
            )
            .on_click(move |_, _, cx| attach_c.update(cx, |c, cx| c.pick_attachment(cx))),
        )
        .child(section_head("Modes", palette))
        .child(
            row(
                format!("plus-plan-{slot_tag}"),
                IconName::FileText,
                "Plan mode",
                "Plan first, ask before editing",
            )
            .child(sw)
            .on_click(move |_, _, cx| plan_c.update(cx, |c, cx| c.toggle_plan_mode(cx))),
        )
        .child(section_head("Tools", palette))
        .child(
            row(
                format!("plus-chg-{slot_tag}"),
                IconName::Eye,
                "Workspace changes",
                "Open Changes lens in right pane",
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_muted),
            )
            .on_click(move |_, _, cx| {
                chg_st.update(cx, |s, cx| {
                    s.right_pane_lens = RightPaneLens::Changes;
                    s.set_right_pane(true, s.right_pane_expanded, cx);
                    cx.notify();
                });
                chg_c.update(cx, |c, cx| c.close_popover(cx));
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
                set_st.update(cx, |s, cx| s.open_settings(cx));
                set_c.update(cx, |c, cx| c.close_popover(cx));
            }),
        )
        .child(
            div()
                .h(px(1.0))
                .mx(px(8.0))
                .my(px(4.0))
                .bg(palette.hairline),
        )
        .child(
            h_flex()
                .h(px(26.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .child(harness_brand_icon(
                    props.harness_brand,
                    12.0,
                    props.harness_dot,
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

pub(super) fn render_access_popover(
    harness_name: &str,
    current_mode: SessionAccessMode,
    admitted: &[AccessModeCapability],
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let mut pop = popover_shell(palette).w(px(320.0)).child(
        div()
            .px(px(10.0))
            .py(px(6.0))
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

    for cap in admitted {
        let is_sel = cap.id == current_mode;
        let cap_id = cap.id;
        let key = access_mode_to_key(cap_id);
        let st = state.clone();
        let comp = composer.clone();
        pop = pop.child(
            h_flex()
                .id(SharedString::from(format!("acc-{slot_tag}-{key}")))
                .px(px(10.0))
                .py(px(8.0))
                .gap(px(10.0))
                .items_start()
                .rounded(px(10.0))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(palette.fill_soft))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.selected_access_mode = Some(cap_id);
                        cx.notify();
                    });
                    comp.update(cx, |c, cx| c.close_popover(cx));
                })
                .child(div().w(px(14.0)).pt(px(2.0)).when(is_sel, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(12.0))
                            .text_color(palette.accent),
                    )
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            div()
                                .w_full()
                                .text_size(px(13.0))
                                .text_color(palette.text_primary)
                                .child(cap.label.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .whitespace_normal()
                                .text_size(px(11.5))
                                .text_color(palette.text_muted)
                                .child(cap.description.clone()),
                        ),
                ),
        );
    }
    pop.into_any_element()
}

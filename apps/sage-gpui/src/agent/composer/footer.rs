//! Calm composer footer outside the input card:
//! `Work in [laptop <Device>] [folder <Project/Choose project>] [branch <branch>]`
//! on the left, `[shield <AccessMode> v]` on the right.

use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;

use super::pill::access_mode_icon;
use super::{ComposerPopover, ComposerView};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

/// Resolved footer geometry for wide single-pane vs compact/split composer docks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FooterLayoutSpec {
    pub show_work_in_prefix: bool,
    pub row_px: f32,
    pub row_gap: f32,
    pub pill_px: f32,
    pub pill_gap: f32,
    pub icon_px: f32,
    pub device_max_w: f32,
    pub project_max_w: f32,
    pub branch_max_w: f32,
    pub access_max_w: f32,
}

/// Computes composer footer spacing; hides the redundant `"Work in"` prefix and tightens pill
/// geometry whenever 2 chats are split side-by-side or the pane is narrow.
pub const fn resolve_footer_layout(narrow: bool, split_active: bool) -> FooterLayoutSpec {
    if narrow || split_active {
        FooterLayoutSpec {
            show_work_in_prefix: false,
            row_px: 2.0,
            row_gap: 4.0,
            pill_px: 6.0,
            pill_gap: 3.5,
            icon_px: 12.0,
            device_max_w: 84.0,
            project_max_w: 112.0,
            branch_max_w: 112.0,
            access_max_w: 144.0,
        }
    } else {
        FooterLayoutSpec {
            show_work_in_prefix: true,
            row_px: 4.0,
            row_gap: 5.0,
            pill_px: 8.0,
            pill_gap: 5.0,
            icon_px: 13.0,
            device_max_w: 120.0,
            project_max_w: 160.0,
            branch_max_w: 140.0,
            access_max_w: 176.0,
        }
    }
}

pub(super) struct FooterProps<'a> {
    pub slot_tag: &'a str,
    pub narrow: bool,
    pub split_active: bool,
    pub device_name: &'a str,
    pub has_project: bool,
    pub project_name: &'a str,
    pub branch_name: Option<&'a str>,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
    pub active_turn: bool,
    pub active_popover: Option<ComposerPopover>,
}

pub(super) fn render_composer_footer(
    props: &FooterProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let slot_tag = props.slot_tag;
    let layout = resolve_footer_layout(props.narrow, props.split_active);
    let hover = palette.row_hover;
    let pill_bg = palette.row_hover.opacity(0.65);
    let is_full_access = props.access_mode == SessionAccessMode::FullAccess;
    let active_turn = props.active_turn;

    let (dev_c, proj_c, branch_c, acc_c) = (
        composer.clone(),
        composer.clone(),
        composer.clone(),
        composer.clone(),
    );

    let border_for = |kind: ComposerPopover| {
        if props.active_popover == Some(kind) {
            palette.hairline_strong
        } else {
            palette.hairline
        }
    };

    let acc_icon_color = if is_full_access {
        palette.warning
    } else {
        palette.text_muted
    };
    let acc_text_color = if is_full_access {
        palette.warning
    } else {
        palette.text_body
    };

    h_flex()
        .h(px(34.0))
        .pt(px(5.0))
        .px(px(layout.row_px))
        .gap(px(layout.row_gap))
        .items_center()
        .when(layout.show_work_in_prefix, |row| {
            row.child(
                div()
                    .mr(px(1.0))
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child("Work in"),
            )
        })
        .child({
            let dev_tip: SharedString = props.device_name.to_owned().into();
            let compact = props.narrow || props.split_active;
            h_flex()
                .id(SharedString::from(format!("comp-foot-dev-{slot_tag}")))
                .h(px(25.0))
                .min_w_0()
                .flex_shrink(if compact { 0.0 } else { 1.0 })
                .px(px(layout.pill_px))
                .gap(px(layout.pill_gap))
                .items_center()
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(border_for(ComposerPopover::Device))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .labeled(dev_tip)
                .on_click(move |_, win, cx| {
                    dev_c.update(cx, |c, cx| {
                        c.toggle_popover(ComposerPopover::Device, win, cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .size(px(layout.icon_px))
                        .flex_shrink_0()
                        .text_color(palette.text_muted),
                )
                .when(!compact, |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .max_w(px(layout.device_max_w))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(palette.text_body)
                            .child(props.device_name.to_owned()),
                    )
                })
        })
        .child({
            let proj_tip: SharedString = props.project_name.to_owned().into();
            let compact = props.narrow || props.split_active;
            h_flex()
                .id(SharedString::from(format!("comp-foot-proj-{slot_tag}")))
                .debug_selector(move || format!("comp-foot-proj-{slot_tag}"))
                .h(px(25.0))
                .min_w_0()
                .flex_shrink(if compact { 0.0 } else { 1.0 })
                .px(px(layout.pill_px))
                .gap(px(layout.pill_gap))
                .items_center()
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(border_for(ComposerPopover::Project))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .map(|chip| {
                    if props.active_popover == Some(ComposerPopover::Project) {
                        chip.role(gpui::Role::Button).aria_label(proj_tip)
                    } else {
                        chip.labeled(proj_tip)
                    }
                })
                .on_click(move |_, win, cx| {
                    proj_c.update(cx, |c, cx| {
                        c.toggle_popover(ComposerPopover::Project, win, cx);
                    });
                })
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(layout.icon_px))
                        .flex_shrink_0()
                        .text_color(if props.has_project {
                            palette.text_muted
                        } else {
                            palette.text_dim
                        }),
                )
                .when(!compact, |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .max_w(px(layout.project_max_w))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(if props.has_project {
                                palette.text_body
                            } else {
                                palette.text_muted
                            })
                            .child(props.project_name.to_owned()),
                    )
                })
        })
        .when(props.has_project, |row| {
            row.when_some(props.branch_name, |row, branch| {
                let br_tip: SharedString = branch.to_owned().into();
                let compact = props.narrow || props.split_active;
                row.child(
                    h_flex()
                        .id(SharedString::from(format!("comp-foot-branch-{slot_tag}")))
                        .debug_selector(move || format!("comp-foot-branch-{slot_tag}"))
                        .h(px(25.0))
                        .min_w_0()
                        .flex_shrink(if compact { 0.0 } else { 1.0 })
                        .px(px(layout.pill_px))
                        .gap(px(layout.pill_gap))
                        .items_center()
                        .rounded_full()
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border_for(ComposerPopover::Branch))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .labeled(br_tip)
                        .on_click(move |_, win, cx| {
                            branch_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Branch, win, cx);
                            });
                        })
                        .child(
                            Icon::new(AssetIcon::GitBranch)
                                .size(px(layout.icon_px))
                                .flex_shrink_0()
                                .text_color(palette.text_muted),
                        )
                        .when(!compact, |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .max_w(px(layout.branch_max_w))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(palette.text_body)
                                    .child(branch.to_owned()),
                            )
                        }),
                )
            })
        })
        .child(div().flex_1().min_w_0())
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-foot-access-{slot_tag}")))
                .h(px(25.0))
                .min_w_0()
                .flex_shrink(0.35)
                .max_w(px(layout.access_max_w))
                .px(px(layout.pill_px))
                .gap(px(layout.pill_gap))
                .items_center()
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(if is_full_access {
                    palette.warning.opacity(0.38)
                } else {
                    border_for(ComposerPopover::Access)
                })
                .when(active_turn, |b| b.opacity(0.45))
                .when(!active_turn, |b| {
                    b.cursor_pointer().hover(move |s| s.bg(hover))
                })
                .on_click(move |_, win, cx| {
                    if !active_turn {
                        acc_c.update(cx, |c, cx| {
                            c.toggle_popover(ComposerPopover::Access, win, cx);
                        });
                    }
                })
                .child(
                    Icon::new(access_mode_icon(props.access_mode))
                        .size(px(layout.icon_px))
                        .flex_shrink_0()
                        .text_color(acc_icon_color),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(acc_text_color)
                        .child(props.access_label.to_owned()),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(10.0))
                        .flex_shrink_0()
                        .text_color(palette.text_dim),
                ),
        )
}

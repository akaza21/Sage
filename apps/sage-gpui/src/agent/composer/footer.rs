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

pub(super) struct FooterProps<'a> {
    pub slot_tag: &'a str,
    pub narrow: bool,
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
        .px(px(4.0))
        .gap(px(5.0))
        .items_center()
        .when(!props.narrow, |row| {
            row.child(
                div()
                    .mr(px(1.0))
                    .text_size(px(11.5))
                    .text_color(palette.text_dim)
                    .child("Work in"),
            )
        })
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-foot-dev-{slot_tag}")))
                .h(px(25.0))
                .min_w_0()
                .flex_shrink(1.0)
                .px(px(8.0))
                .gap(px(5.0))
                .items_center()
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(border_for(ComposerPopover::Device))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    dev_c.update(cx, |c, cx| {
                        c.toggle_popover(ComposerPopover::Device, win, cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .max_w(px(120.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(palette.text_body)
                        .child(props.device_name.to_owned()),
                ),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-foot-proj-{slot_tag}")))
                .h(px(25.0))
                .min_w_0()
                .flex_shrink(1.0)
                .px(px(8.0))
                .gap(px(5.0))
                .items_center()
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(border_for(ComposerPopover::Project))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    proj_c.update(cx, |c, cx| {
                        c.toggle_popover(ComposerPopover::Project, win, cx);
                    });
                })
                .child(Icon::new(IconName::Folder).size(px(13.0)).text_color(
                    if props.has_project {
                        palette.text_muted
                    } else {
                        palette.text_dim
                    },
                ))
                .child(
                    div()
                        .max_w(px(160.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(if props.has_project {
                            palette.text_body
                        } else {
                            palette.text_muted
                        })
                        .child(props.project_name.to_owned()),
                ),
        )
        .when(props.has_project, |row| {
            row.when_some(props.branch_name, |row, branch| {
                row.child(
                    h_flex()
                        .id(SharedString::from(format!("comp-foot-branch-{slot_tag}")))
                        .h(px(25.0))
                        .min_w_0()
                        .flex_shrink(1.0)
                        .px(px(8.0))
                        .gap(px(5.0))
                        .items_center()
                        .rounded_full()
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border_for(ComposerPopover::Branch))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, win, cx| {
                            branch_c.update(cx, |c, cx| {
                                c.toggle_popover(ComposerPopover::Branch, win, cx);
                            });
                        })
                        .child(
                            Icon::new(AssetIcon::GitBranch)
                                .size(px(13.0))
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .max_w(px(140.0))
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(palette.text_body)
                                .child(branch.to_owned()),
                        ),
                )
            })
        })
        .child(div().flex_1())
        .child(
            h_flex()
                .id(SharedString::from(format!("comp-foot-access-{slot_tag}")))
                .h(px(25.0))
                .min_w_0()
                .flex_shrink(1.0)
                .max_w(px(176.0))
                .px(px(8.0))
                .gap(px(5.0))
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
                        .size(px(13.0))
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
                        .text_color(palette.text_dim),
                ),
        )
}

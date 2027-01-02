//! Calm composer footer outside the input card:
//! `Work in [laptop <Device>] [folder <Project/Choose project>] [branch <branch>]`
//! on the left, `[shield <AccessMode> v]` on the right.

use gpui::{
    App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;

use super::pill::access_mode_icon;
use super::popover_router::opens;
use super::target::SlotProject;
use super::{ComposerPopover, ComposerView};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
    KeyboardStop as _, Labeled as _, Named as _, host_icon_for, tinted_icon, words,
};

/// Resolved footer geometry for wide single-pane vs compact/split composer docks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FooterLayoutSpec {
    pub show_work_in_prefix: bool,
    pub show_chip_labels: bool,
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

const COMPACT_CHIP_LABELS_MIN_WIDTH_PX: f32 = 340.0;

/// Computes composer footer spacing; hides the redundant `"Work in"` prefix and tightens pill
/// geometry whenever 2 chats are split side-by-side or the pane is narrow, while keeping chip
/// labels visible as long as horizontal space remains.
pub const fn resolve_footer_layout(narrow: bool, split_active: bool) -> FooterLayoutSpec {
    resolve_footer_layout_for_width(if narrow { 520.0 } else { 760.0 }, split_active)
}

pub const fn resolve_footer_layout_for_width(pane_w: f32, split_active: bool) -> FooterLayoutSpec {
    let narrow = pane_w < 700.0;
    let show_chip_labels = pane_w >= COMPACT_CHIP_LABELS_MIN_WIDTH_PX;
    if narrow || split_active {
        FooterLayoutSpec {
            show_work_in_prefix: false,
            show_chip_labels,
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
            show_chip_labels: true,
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
    pub view: &'a ComposerView,
    pub pane_w: f32,
    pub split_active: bool,
    pub project: Option<&'a SlotProject>,
    pub branch_name: Option<&'a str>,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
    pub is_access_known: bool,
    pub active_turn: bool,
}

pub(super) fn render_composer_footer(
    props: &FooterProps<'_>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
    cx: &App,
) -> impl IntoElement + use<> {
    let (slot_tag, open) = (props.view.slot.tag(), props.view.active_popover);
    let layout = resolve_footer_layout_for_width(props.pane_w, props.split_active);
    let shows_prefix = layout.show_work_in_prefix;
    let shows_names = layout.show_chip_labels;
    let hover = palette.row_hover;
    let shell = |name: &str, menu: ComposerPopover| {
        h_flex()
            .named(format!("comp-foot-{name}-{slot_tag}"))
            .h(px(25.0))
            .min_w_0()
            .px(px(layout.pill_px))
            .gap(px(layout.pill_gap))
            .items_center()
            .rounded_full()
            .bg(palette.row_hover.opacity(0.65))
            .border_1()
            .border_color(if open == Some(menu) {
                palette.hairline_strong
            } else {
                palette.hairline
            })
    };
    let place = |name: &str, menu, icon: Icon, text: &str, max_w: f32, is_set: bool| {
        let (icon_color, color) = if is_set {
            (palette.text_muted, palette.text_body)
        } else {
            (palette.text_dim, palette.text_muted)
        };
        let text = text.to_owned();
        shell(name, menu)
            .flex_shrink(if shows_names { 1.0 } else { 0.0 })
            .cursor_pointer()
            .hover(move |chip| chip.bg(hover))
            .map(|chip| {
                if menu == ComposerPopover::Project && open == Some(menu) {
                    chip.role(Role::Button).aria_label(text.clone())
                } else {
                    chip.labeled(text.clone())
                }
            })
            .keyboard_stop(palette)
            .on_click(opens(composer, menu))
            .child(tinted_icon(icon, layout.icon_px, icon_color).flex_shrink_0())
            .when(shows_names, |chip| {
                chip.child(
                    words(11.5, color, text)
                        .min_w_0()
                        .max_w(px(max_w))
                        .truncate(),
                )
            })
    };

    let state = props.view.state.read(cx);
    let active_host = state.active_host_id();
    let host_icon = host_icon_for(&active_host);
    let host_name = state.host_display_name(&active_host);
    let device = place(
        "dev",
        ComposerPopover::Device,
        host_icon.into(),
        &host_name,
        layout.device_max_w,
        true,
    );
    let project = place(
        "proj",
        ComposerPopover::Project,
        IconName::Folder.into(),
        props
            .project
            .map_or("Choose project", |project| &project.name),
        layout.project_max_w,
        props.project.is_some(),
    );
    let branch = props.branch_name.filter(|_| props.project.is_some());
    let branch = branch.map(|branch| {
        place(
            "branch",
            ComposerPopover::Branch,
            AssetIcon::GitBranch.into(),
            branch,
            layout.branch_max_w,
            true,
        )
    });
    let is_full_access = props.access_mode == SessionAccessMode::FullAccess;
    let (icon_color, color) = if is_full_access {
        (palette.warning, palette.warning)
    } else {
        (palette.text_muted, palette.text_body)
    };
    let access = shell("access", ComposerPopover::Access)
        .flex_shrink(0.35)
        .max_w(px(layout.access_max_w))
        .when(is_full_access, |chip| {
            chip.border_color(palette.warning.opacity(0.38))
        })
        .map(|chip| {
            if props.active_turn {
                return chip.opacity(0.45);
            }
            chip.cursor_pointer()
                .hover(move |chip| chip.bg(hover))
                .keyboard_stop(palette)
                .on_click(opens(composer, ComposerPopover::Access))
        })
        .role(Role::Button)
        .aria_label(format!("Access: {}", props.access_label))
        .child(
            tinted_icon(
                access_mode_icon(props.access_mode),
                layout.icon_px,
                icon_color,
            )
            .flex_shrink_0(),
        )
        .child(
            words(11.5, color, props.access_label.to_owned())
                .min_w_0()
                .truncate(),
        )
        .child(tinted_icon(IconName::ChevronDown, 10.0, palette.text_dim).flex_shrink_0());

    h_flex()
        .h(px(34.0))
        .pt(px(5.0))
        .px(px(layout.row_px))
        .gap(px(layout.row_gap))
        .items_center()
        .when(shows_prefix, |row| {
            row.child(
                words(11.5, palette.text_dim, "Work in")
                    .mr(px(1.0))
                    .flex_shrink_0(),
            )
        })
        .child(device)
        .child(project)
        .children(branch)
        .child(div().flex_1().min_w_0())
        .children(props.is_access_known.then_some(access))
}

use gpui::{
    FontWeight, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::popover::popover_menu_row_shell;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::ComputerStatus;

pub(super) fn host_row(
    id: String,
    icon: AssetIcon,
    status: &ComputerStatus,
    name: String,
    sub: String,
    selected: bool,
    palette: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let sel = id.clone();
    let mark = SharedString::from(format!("{id}-status"));
    popover_menu_row_shell(SharedString::from(id), palette)
        .debug_selector(move || sel.clone())
        .h(px(38.0))
        .when(selected, |row| row.bg(palette.row_selected))
        .child(Icon::new(icon).size(px(14.0)).text_color(if selected {
            palette.text_primary
        } else {
            palette.text_muted
        }))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(status.mark(mark))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_px(12.0))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(palette.text_primary)
                                .child(name),
                        ),
                )
                .child(
                    div()
                        .text_size(ui_px(10.5))
                        .text_color(palette.text_dim)
                        .truncate()
                        .child(sub),
                ),
        )
        .when(selected, |row| {
            row.child(
                Icon::new(IconName::Check)
                    .size(px(13.0))
                    .text_color(palette.accent),
            )
        })
}

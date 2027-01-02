use gpui::{Context, StatefulInteractiveElement as _};

use super::row_list::ListPage;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{CanDisable, MenuRow};

pub(super) fn menu_item<V: ListPage>(
    row: MenuRow,
    order: usize,
    palette: &SagePalette,
    cx: &Context<V>,
    run: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> CanDisable {
    row.build_focusable(order, palette)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.close_menu(cx);
            run(this, cx);
        }))
}

//! Archived-threads link row rendered at the bottom of `surface/recents.rs`.

use gpui::{
    Context, Div, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::row_list::ListPage as _;
use super::super::row_parts::selectable_row;
use super::{ARCHIVE_KEY, ARCHIVE_PX, RecentsPage};
use sage_gpui_core::theme::{SagePalette, ui_px};

impl RecentsPage {
    pub(super) fn render_archive_link(
        &self,
        count: usize,
        palette: SagePalette,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let (selected, focused) = self.list.highlight_of(ARCHIVE_KEY, window);
        let icon = |icon: Icon| icon.size(px(14.0)).text_color(palette.text_muted);
        h_flex().h(px(ARCHIVE_PX)).pt(px(16.0)).child(
            selectable_row(
                "surface-archive-link".to_owned(),
                "Archived threads",
                32.0,
                selected,
                focused,
                palette,
            )
            .w_auto()
            .px(px(8.0))
            .ml(px(-8.0))
            .gap(px(7.0))
            .text_size(ui_px(13.0))
            .text_color(palette.text_muted)
            .on_click(cx.listener(|this, _, _, cx| this.activate(ARCHIVE_KEY, cx)))
            .child(icon(Icon::new(AssetIcon::Archive)))
            .child("Archived threads")
            .child(count.to_string())
            .child(icon(Icon::new(IconName::ChevronRight))),
        )
    }
}

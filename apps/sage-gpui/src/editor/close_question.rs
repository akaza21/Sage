use gpui::{AnyElement, Context, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use crate::theme::SagePalette;

use super::EditorView;

pub(super) fn render_close_confirm_banner(
    tab_id: String,
    tab_title: String,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let id_save = tab_id.clone();
    let id_discard = tab_id;

    h_flex()
        .h(px(34.0))
        .w_full()
        .px_3()
        .flex_shrink_0()
        .justify_between()
        .gap_2()
        .bg(palette.subcard)
        .border_b_1()
        .border_color(palette.warning)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .text_color(palette.warning),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(format!("Save changes to {tab_title} before closing?")),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(
                    Button::new("editor-close-confirm-save")
                        .xsmall()
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_save_and_close(&id_save, cx);
                        })),
                )
                .child(
                    Button::new("editor-close-confirm-discard")
                        .debug_selector(|| "editor-close-discard".to_owned())
                        .xsmall()
                        .danger()
                        .label("Discard")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_discard_and_close(&id_discard, cx);
                        })),
                )
                .child(
                    Button::new("editor-close-confirm-cancel")
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_close_tab = None;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, px,
};
use gpui_component::{h_flex, v_flex};

use super::{NowPage, page_title};
use sage_gpui_chat::agent::STARTER_PROMPTS;
use sage_gpui_core::theme::{SagePalette, ui_px};

impl NowPage {
    pub(super) fn render_welcome(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (hover, focus) = (palette.row_hover, palette.accent);
        v_flex()
            .debug_selector(|| "now-welcome".to_owned())
            .size_full()
            .items_center()
            .justify_center()
            .pb(px(87.0))
            .child(
                page_title("What should we work on?", palette)
                    .line_height(ui_px(46.0))
                    .mb(px(12.0)),
            )
            .child(
                gpui::div()
                    .w_full()
                    .max_w(px(744.0))
                    .child(self.composer.clone()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .px(px(24.0))
                    .gap(px(8.0))
                    .children(STARTER_PROMPTS.map(|(label, prompt)| {
                        h_flex()
                            .id(label)
                            .role(Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .h(px(30.0))
                            .px(px(14.0))
                            .items_center()
                            .rounded(px(15.0))
                            .bg(palette.composer)
                            .border_1()
                            .border_color(palette.hairline_strong)
                            .text_size(ui_px(12.5))
                            .text_color(palette.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .focus_visible(move |s| s.border_color(focus))
                            .on_click(cx.listener(move |page, _, window, cx| {
                                let chosen = page.state.read(cx).new_thread_project().is_some();
                                page.composer.update(cx, |composer, cx| {
                                    composer.set_draft(prompt, window, cx);
                                    if !chosen {
                                        composer.toggle_project_popover_from_hero(window, cx);
                                    }
                                });
                            }))
                            .child(label)
                    })),
            )
    }
}

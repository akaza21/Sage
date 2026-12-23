use gpui::{Context, Window, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};

use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

use super::code_tab::CodeTabView;
use super::rail_search_filters::input_shell;

impl CodeTabView {
    pub(super) fn toggle_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.goto_open {
            self.close_goto(window, cx);
        } else {
            self.open_goto(window, cx);
        }
    }

    pub(super) fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goto_open = true;
        self.goto_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn close_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goto_open = false;
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }

    pub(super) fn submit_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.goto_input.read(cx).value().trim().parse::<usize>();
        if let Ok(line) = line
            && line > 0
        {
            self.goto_open = false;
            self.go_to_line(line, window, cx);
        }
    }

    pub(super) fn render_goto(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = cx.entity_id();
        h_flex()
            .occlude()
            .w(px(280.0))
            .p(px(8.0))
            .gap(px(6.0))
            .rounded(px(10.0))
            .bg(palette.popover)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .child(input_shell(&self.goto_input, None, [34.0, 13.0], palette))
            .child(
                Button::new(("code-goto-submit", id))
                    .xsmall()
                    .primary()
                    .label("Go")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_goto_line(window, cx);
                    })),
            )
            .child(
                ghost_icon_button(("code-goto-close", id), IconName::Close, "Close go to line")
                    .on_click(cx.listener(|this, _, window, cx| this.close_goto(window, cx))),
            )
    }
}

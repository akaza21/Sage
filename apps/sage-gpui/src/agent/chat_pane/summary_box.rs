use gpui::{
    AnyElement, App, EntityId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    canvas, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::text::TextView;
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_acp_protocol::intent::ToolCategory;

use super::approval::{extract_plan_markdown_body, hides_part, is_plan_approval_card};
use super::md_style::chat_text_view_style;
use crate::requests::{change_lines, is_cut, is_file_change};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

#[derive(Default)]
pub(crate) struct SummaryBox {
    scroll: ScrollHandle,
    pub(crate) shown_all: bool,
}

pub(crate) struct Summary<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub text: &'a str,
    pub category: ToolCategory,
    pub is_plan_approval: bool,
    pub opened_height: Option<Pixels>,
}

impl SummaryBox {
    pub(crate) fn hides_text(&self) -> bool {
        !self.shown_all && is_cut(&self.scroll)
    }

    pub(crate) fn show_all(&mut self) {
        self.shown_all = true;
    }

    pub(crate) fn render(
        &self,
        summary: &Summary<'_>,
        view: EntityId,
        palette: &SagePalette,
        on_show_all: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let Summary {
            slot_tag,
            item_id,
            text,
            ..
        } = summary;
        let is_plan = is_plan_approval_card(summary.is_plan_approval, text);
        let is_hidden_cmd = hides_part(text, summary.category);
        let closed_height = px(if is_plan { 260.0 } else { 146.0 });
        let height = if self.shown_all {
            summary.opened_height
        } else {
            Some(closed_height)
        };
        let cut = is_cut(&self.scroll);
        let measured = self.scroll.clone();
        let text_box = div()
            .id(SharedString::from(format!("perm-sum-{slot_tag}-{item_id}")))
            .debug_selector(move || {
                if is_plan {
                    "perm-plan-markdown-card".into()
                } else {
                    "perm-summary".into()
                }
            })
            .w_full()
            .min_w_0()
            .min_h(px(36.0))
            .when_some(height, |text_box, height| text_box.max_h(height))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .rounded(px(8.0))
            .bg(palette.card)
            .border_1()
            .border_color(if is_hidden_cmd {
                palette.warning.opacity(0.45)
            } else {
                palette.hairline
            })
            .text_color(palette.text_body)
            .map(|text_box| {
                if is_plan {
                    text_box
                        .px(px(12.0))
                        .py(px(10.0))
                        .text_size(px(12.5))
                        .line_height(px(19.0))
                        .child(
                            TextView::markdown(
                                SharedString::from(format!("perm-plan-md-{slot_tag}-{item_id}")),
                                extract_plan_markdown_body(text).to_owned(),
                            )
                            .style(chat_text_view_style()),
                        )
                } else {
                    text_box
                        .px(px(10.0))
                        .py(px(8.0))
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .map(|text_box| {
                            if is_file_change(summary.category) {
                                text_box.child(change_lines(text, palette))
                            } else {
                                text_box.child((*text).to_owned())
                            }
                        })
                }
            });
        let note_height = if cut { 26.0 } else { 0.0 };
        let warning_height = if is_hidden_cmd { 44.0 } else { 0.0 };
        v_flex()
            .w_full()
            .min_w_0()
            .min_h(px(36.0 + note_height + warning_height))
            .gap(px(6.0))
            .child(
                v_flex()
                    .min_h(px(36.0))
                    .relative()
                    .child(text_box)
                    .child(
                        canvas(
                            move |_, window, cx| {
                                if is_cut(&measured) != cut {
                                    window.defer(cx, move |_, cx| cx.notify(view));
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .size_0(),
                    )
                    .when(cut, |area| area.child(Scrollbar::vertical(&self.scroll))),
            )
            .when(cut, |column| {
                column.child(self.render_cut_note(slot_tag, palette, on_show_all))
            })
            .when(is_hidden_cmd, |column| {
                column.child(
                    div()
                        .debug_selector(|| "perm-hidden-deny-warning".into())
                        .text_size(px(11.5))
                        .text_color(palette.warning)
                        .child(
                            "Deny is selected by default because Sage could not safely display all of this.",
                        ),
                )
            })
            .into_any_element()
    }

    fn render_cut_note(
        &self,
        slot_tag: &str,
        palette: &SagePalette,
        on_show_all: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let hover = palette.text_primary;
        h_flex()
            .debug_selector(|| "perm-summary-cut".into())
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(palette.warning)
            .child(if self.shown_all {
                "Scroll to read the rest."
            } else {
                "The end is not shown."
            })
            .when(!self.shown_all, |note| {
                note.child(
                    div()
                        .id(SharedString::from(format!("perm-show-all-{slot_tag}")))
                        .debug_selector(|| "perm-show-all".into())
                        .role(Role::Button)
                        .aria_label("Show all")
                        .tab_index(0)
                        .cursor_pointer()
                        .font_medium()
                        .text_color(palette.accent_text)
                        .hover(move |s| s.text_color(hover))
                        .focus_visible(move |s| s.text_color(hover))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            on_show_all(window, cx);
                        })
                        .child("Show all"),
                )
            })
            .into_any_element()
    }
}

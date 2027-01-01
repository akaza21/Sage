//! Draws the small view of one change: a title with buttons, and the old and new lines.

use std::ops::Range;

use gpui::{
    AnyElement, Context, MouseDownEvent, Pixels, SharedString, Window, div, prelude::*, px,
    uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_git::blocks::BlockAction;

use sage_gpui_core::highlight::{HScrollHeight, axis_locked_hscroll_box};
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{first_click, ghost_icon_button};

use super::change_peek::{ChangePeek, peek_id};
use super::code_tab::CodeTabView;
use super::code_tab_bar::file_basename;
use super::diff_render::{MONO_CHAR_WIDTH, unified_line_cells, unified_row_bg};

const HEADER_PX: f32 = 28.0;
const ROW_PX: f32 = 20.0;
const MAX_ROWS_PX: f32 = 160.0;
const RIGHT_GAP_PX: f32 = 24.0;

impl ChangePeek {
    fn height(&self) -> Pixels {
        px(HEADER_PX + 2.0 + (self.rows.len() as f32 * ROW_PX).min(MAX_ROWS_PX))
    }
}

impl CodeTabView {
    pub(super) fn render_change_peek(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let peek = self.peek.as_ref()?;
        let bars = self.gutter_decorations.get_ranges(cx);
        let area = self.change_area(self.changes.get(peek.change)?, &bars, cx)?;
        let editor = self.editor.read(cx);
        let input = editor.input_bounds();
        let left =
            input.origin.x - self.body_bounds.get().origin.x + editor.text_origin_offset()?;
        let height = peek.height();
        let above = area.start - height;
        let top = if area.end + height > input.size.height && above >= px(0.0) {
            above
        } else {
            area.end
        };
        let code_px = self.options.font_size;
        let content_width = peek.max_chars as f32 * code_px * MONO_CHAR_WIDTH + 140.0;
        let rows = uniform_list(
            "change-peek-rows",
            peek.rows.len(),
            cx.processor(move |view, range: Range<usize>, _, _| {
                let Some(peek) = &view.peek else {
                    return Vec::new();
                };
                range
                    .filter_map(|ix| peek.rows.get(ix))
                    .map(|row| {
                        h_flex()
                            .h(px(ROW_PX))
                            .w_full()
                            .whitespace_nowrap()
                            .when_some(unified_row_bg(row, palette), |line, bg| line.bg(bg))
                            .children(unified_line_cells(row, true, &peek.syntax, palette))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full();
        Some(
            div()
                .debug_selector({
                    let change = peek.change;
                    move || peek_id(change)
                })
                .on_mouse_down_out(cx.listener(|this, down: &MouseDownEvent, window, cx| {
                    if let Some(peek) = &this.peek {
                        let id = peek_id(peek.change);
                        PopoverDismissRegistry::dismiss_outside(&id, down.position, cx);
                        this.close_peek(window, cx);
                    }
                }))
                .track_focus(&self.peek_focus)
                .occlude()
                .absolute()
                .top(top)
                .left(left)
                .right(px(RIGHT_GAP_PX))
                .h(height)
                .overflow_hidden()
                .rounded(px(6.0))
                .border_1()
                .border_color(palette.accent)
                .bg(palette.surface_elevated)
                .shadow_lg()
                .child(self.render_peek_header(peek, palette, cx))
                .child(
                    div()
                        .h(height - px(HEADER_PX + 2.0))
                        .flex()
                        .flex_col()
                        .font_family(self.options.font_family.clone())
                        .text_size(px(code_px))
                        .line_height(px(ROW_PX))
                        .child(axis_locked_hscroll_box(
                            "change-peek-scroll",
                            HScrollHeight::Fill,
                            None,
                            0.0,
                            None,
                            div()
                                .min_w(px(content_width))
                                .size_full()
                                .child(rows)
                                .into_any_element(),
                        )),
                )
                .into_any_element(),
        )
    }

    fn render_peek_header(
        &self,
        peek: &ChangePeek,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.changes.len();
        let noun = if count == 1 { "change" } else { "changes" };
        let place = format!("{} of {count} {noun}", peek.change + 1);
        let about = match (peek.asks_undo, &peek.unstaged) {
            (true, _) => "Undo this change? This cannot be taken back.".to_owned(),
            (false, Some(_)) => format!("Git Local Changes (Working Tree) · {place}"),
            (false, None) if peek.is_new_file => format!("New file · {place}"),
            (false, None) => format!("Staged, or staged in part · {place}"),
        };
        let header = h_flex()
            .h(px(HEADER_PX))
            .pl(px(10.0))
            .pr(px(6.0))
            .gap(px(4.0))
            .text_xs()
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(
                        file_basename(&self.document.read(cx).resource.relative_path).to_owned(),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(4.0))
                    .truncate()
                    .text_color(palette.text_muted)
                    .child(about),
            );
        let busy = self.is_changing_peek();
        if peek.asks_undo {
            return header
                .child(
                    Button::new("change-peek-keep")
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.cancel_undo(window, cx);
                        })),
                )
                .child(
                    Button::new("change-peek-undo")
                        .debug_selector(|| "change-peek-undo".into())
                        .xsmall()
                        .danger()
                        .label("Revert")
                        .disabled(busy)
                        .on_click(first_click(cx.listener(|this, _, window, cx| {
                            this.use_change(BlockAction::Undo, window, cx);
                        }))),
                )
                .into_any_element();
        }
        let button = |icon: Icon,
                      label: &'static str,
                      disabled: bool,
                      run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            ghost_icon_button(SharedString::from(label), icon, label)
                .small()
                .debug_selector(move || label.into())
                .with_size(px(20.0))
                .size(px(22.0))
                .disabled(disabled)
                .on_click(first_click(
                    cx.listener(move |this, _, window, cx| run(this, window, cx)),
                ))
        };
        let staged = busy || peek.unstaged.is_none();
        let alone = busy || count < 2;
        header
            .child(button(
                Icon::new(IconName::Plus),
                "Stage Change",
                staged,
                |this, window, cx| this.use_change(BlockAction::Stage, window, cx),
            ))
            .child(button(
                Icon::new(AssetIcon::Undo2),
                "Revert Change",
                staged,
                |this, window, cx| this.ask_to_undo(window, cx),
            ))
            .child(button(
                Icon::new(IconName::ArrowUp),
                "Show Previous Change",
                alone,
                |this, window, cx| this.step_change(false, window, cx),
            ))
            .child(button(
                Icon::new(IconName::ArrowDown),
                "Show Next Change",
                alone,
                |this, window, cx| this.step_change(true, window, cx),
            ))
            .child(button(
                Icon::new(IconName::Close),
                "Close Change",
                false,
                |this, window, cx| {
                    this.close_peek(window, cx);
                },
            ))
            .into_any_element()
    }
}

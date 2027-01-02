//! Editor frame: the left card, the center with the panel below it, the docked chat, and the
//! status bar. Drag widths stay local to the view and are saved once, on drop.

use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, Div, DragMoveEvent, Pixels, StyleRefinement, Window, div, prelude::*,
    px,
};
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::{EDITOR_PANEL_BOUNDS, EDITOR_TOOL_RAIL_BOUNDS, WorkbenchWindowMode};
use sage_ui_model::EditorChatPopoverMode;

use sage_gpui_core::shell_shared::splitter::{
    SPLITTER_WIDTH_PX, SplitterDrag, SplitterKind, render_horizontal_splitter,
    render_vertical_splitter_with_click,
};
use sage_gpui_core::state::EditorRailTab;
use sage_gpui_core::state::editor_chat::EditorPart;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::cached_unless_screen_reader;
use sage_gpui_core::workbench_shared::EDITOR_CHAT_WIDTH;

use super::rail_activity::activity_bar_width;
use super::status_bar::render_status_bar;
use super::{EditorView, FindInFile};

const SECOND_CLICK_WAIT: Duration = Duration::from_millis(300);
const PANEL_MAX_VIEWPORT_SHARE: f32 = 0.6;
const TRAY_PAD_PX: f32 = 8.0;
const OUTER_CARD_RADIUS_PX: f32 = 10.0;
const CARD_GAP_PX: f32 = 4.0;
const CHAT_COVERS_CODE_BELOW_PX: f32 = 860.0;
const CODE_MIN_WIDTH_PX: f32 = 240.0;
const SPLITTER_OVERLAP: Pixels = px((CARD_GAP_PX - SPLITTER_WIDTH_PX) / 2.0);

fn frame_card(palette: SagePalette) -> Div {
    v_flex()
        .w_full()
        .min_h_0()
        .rounded(px(OUTER_CARD_RADIUS_PX))
        .border_1()
        .border_color(palette.hairline)
        .bg(palette.card)
        .overflow_hidden()
}

fn is_narrow(window: &Window) -> bool {
    f32::from(window.viewport_size().width) < CHAT_COVERS_CODE_BELOW_PX
}

fn clamp_panel_height(height: f32, window: &Window) -> f32 {
    let min = f32::from(EDITOR_PANEL_BOUNDS.0);
    let max = f32::from(window.viewport_size().height) * PANEL_MAX_VIEWPORT_SHARE;
    height.round().clamp(min, max.max(min))
}

#[derive(Clone, Copy, Default)]
pub(super) struct OpenSides {
    chat: bool,
    side_bar: bool,
    panel: bool,
}

impl EditorView {
    pub(super) fn shows_center(&self, window: &Window, cx: &App) -> bool {
        let state = self.state.read(cx);
        let chat_covers_code =
            state.editor_chat_mode() == EditorChatPopoverMode::Docked && is_narrow(window);
        !chat_covers_code && !(state.terminal_open && state.editor_panel_fills_center)
    }

    pub(super) fn keep_one_side_open(&mut self, window: &Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.window_mode != WorkbenchWindowMode::Editor {
            return;
        }
        let open = OpenSides {
            chat: state.editor_chat_mode() == EditorChatPopoverMode::Docked,
            side_bar: !state.sidebar_collapsed,
            panel: state.terminal_open,
        };
        let covers_code = open.chat && is_narrow(window);
        let search_is_shown = state.editor_rail_tab == EditorRailTab::Search;
        let before = std::mem::replace(&mut self.open_sides, open);
        let cards = EDITOR_CHAT_WIDTH + state.editor_tool_rail_width + activity_bar_width(state);
        let code =
            f32::from(window.viewport_size().width) - cards - TRAY_PAD_PX * 2.0 - CARD_GAP_PX * 2.0;
        let fits_one = is_narrow(window) || code < CODE_MIN_WIDTH_PX;
        self.state.update(cx, |state, cx| {
            state.set_editor_chat_covers_code(covers_code, cx);
        });
        let chat_has_keyboard = self.review_popover.read(cx).has_keyboard(window, cx);
        let asked = self
            .state
            .update(cx, |state, _| state.take_editor_part_asked());
        self.side_bar_steps_aside &= !open.side_bar;
        if !fits_one {
            let side_bar_returns = std::mem::take(&mut self.side_bar_steps_aside);
            self.state.update(cx, |state, cx| {
                if side_bar_returns {
                    state.toggle_sidebar(cx);
                }
                state.bring_editor_chat_back(cx);
            });
            return;
        }
        let code_is_wanted = is_narrow(window) && (asked.is_some() || open.panel != before.panel);
        let panel_is_new = asked == Some(EditorPart::Panel) || (open.panel && !before.panel);
        if !open.chat || !(open.side_bar || code_is_wanted) {
            return;
        }
        let side_bar_is_new = open.side_bar && !before.side_bar;
        let chat_is_wanted = !side_bar_is_new && (!before.chat || chat_has_keyboard);
        if chat_is_wanted && !code_is_wanted {
            self.side_bar_steps_aside = true;
            self.state.update(cx, |state, cx| state.toggle_sidebar(cx));
            return;
        }
        let code_takes_keyboard = !panel_is_new && !(side_bar_is_new && search_is_shown);
        self.state.update(cx, |state, cx| {
            state.put_editor_chat_aside(code_takes_keyboard, cx);
        });
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        let (width, height) = (self.drag_rail_width.take(), self.drag_panel_height.take());
        if width.is_none() && height.is_none() {
            return;
        }
        self.rail
            .update(cx, |rail, cx| rail.set_live_width(None, cx));
        self.state.update(cx, |s, cx| {
            if let Some(width) = width {
                s.set_editor_tool_rail_width(width, cx);
            }
            s.editor_panel_height = height.unwrap_or(s.editor_panel_height);
            s.persist_layout();
        });
        cx.notify();
    }

    fn click_side_bar_edge(&mut self, click: &ClickEvent, cx: &mut Context<Self>) {
        if click.click_count() > 1 {
            self.side_bar_click = None;
            self.drag_rail_width = Some(f32::from(EDITOR_TOOL_RAIL_BOUNDS.1));
            self.state.update(cx, |s, cx| {
                s.sidebar_collapsed = false;
                cx.notify();
            });
            return self.finish_drag(cx);
        }
        self.side_bar_click = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SECOND_CLICK_WAIT).await;
            let _ = this.update(cx, |this, cx| {
                this.state.update(cx, |s, cx| {
                    s.sidebar_collapsed = !s.sidebar_collapsed;
                    cx.notify();
                });
            });
        }));
    }

    fn drag_side_bar(&mut self, event: &DragMoveEvent<SplitterDrag>, cx: &mut Context<Self>) {
        if event.drag(cx).kind != SplitterKind::EditorToolRail {
            return;
        }
        self.side_bar_click = None;
        let state = self.state.read(cx);
        let from_edge = f32::from(if state.is_editor_side_bar_right() {
            event.bounds.right() - event.event.position.x
        } else {
            event.event.position.x - event.bounds.left()
        });
        let width = (from_edge - TRAY_PAD_PX - CARD_GAP_PX * 0.5 - activity_bar_width(state))
            .round()
            .clamp(
                f32::from(EDITOR_TOOL_RAIL_BOUNDS.0),
                f32::from(EDITOR_TOOL_RAIL_BOUNDS.2),
            );
        if self.drag_rail_width != Some(width) {
            self.drag_rail_width = Some(width);
            self.rail
                .update(cx, |rail, cx| rail.set_live_width(Some(width), cx));
            cx.notify();
        }
    }

    fn drag_panel(
        &mut self,
        event: &DragMoveEvent<SplitterDrag>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).kind != SplitterKind::EditorPanel {
            return;
        }
        let from_bottom = f32::from(event.bounds.bottom() - event.event.position.y);
        let height = clamp_panel_height(from_bottom - CARD_GAP_PX * 0.5, window);
        if self.drag_panel_height != Some(height) {
            self.drag_panel_height = Some(height);
            cx.notify();
        }
    }

    fn render_side_bar_edge(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement {
        div().h_full().flex_shrink_0().mx(SPLITTER_OVERLAP).child(
            render_vertical_splitter_with_click(
                "splitter-editor-tool-rail",
                SplitterKind::EditorToolRail,
                self.drag_rail_width.is_some(),
                palette,
                Some(cx.listener(|this, click, _, cx| this.click_side_bar_edge(click, cx))),
            ),
        )
    }

    fn render_panel_edge(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("editor-panel-edge")
            .debug_selector(|| "editor-panel-edge".to_owned())
            .w_full()
            .flex_shrink_0()
            .my(SPLITTER_OVERLAP)
            .on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                if click.click_count() == 2 {
                    this.drag_panel_height = Some(f32::from(EDITOR_PANEL_BOUNDS.1));
                    this.finish_drag(cx);
                }
            }))
            .child(render_horizontal_splitter(
                "splitter-editor-panel",
                SplitterKind::EditorPanel,
                false,
                palette,
            ))
    }

    fn redraw_if_focus_moved_while_drawing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| {
            let focus = window.focused(cx);
            if this.drawn_focus != focus {
                this.drawn_focus = focus;
                window.refresh();
            }
        });
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.redraw_if_focus_moved_while_drawing(window, cx);
        if !cx.has_active_drag() {
            self.finish_drag(cx);
        }
        let st = self.state.read(cx);
        let palette = st.palette();
        let chat_mode = st.editor_chat_mode();
        let chat_covers_code = chat_mode == EditorChatPopoverMode::Docked && is_narrow(window);
        let side_bar_is_right = st.is_editor_side_bar_right();
        let show_status = st.is_editor_option_on("editor.statusBar");
        let panel_open = st.terminal_open;
        let (dragged_height, saved_height) = (self.drag_panel_height, st.editor_panel_height);
        let panel_fills_center = panel_open && st.editor_panel_fills_center;

        let (sides, active_meta) = self.render_sides(palette, window, cx);
        let (code, document) = (self.active_code_view(cx), self.active_document(cx));
        let rail = self.rail.clone();
        cx.defer(move |cx| rail.update(cx, |rail, cx| rail.follow_file(code, document, cx)));
        let status = show_status
            .then(|| render_status_bar(&self.state, &self.rail, active_meta, palette, cx));
        let file_menu = self.render_file_menu(window, cx);
        let panel_height = clamp_panel_height(dragged_height.unwrap_or(saved_height), window);
        let side_bar = StyleRefinement::default()
            .h_full()
            .flex_shrink_0()
            .w(self.rail.read(cx).full_width(window, cx));

        let editor_card = frame_card(palette)
            .flex_1()
            .child(div().flex_1().min_h_0().w_full().child(sides));
        let panel_card = frame_card(palette)
            .debug_selector(|| "editor-panel".to_owned())
            .child(self.terminal_dock.clone());
        let center = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .on_drag_move::<SplitterDrag>(cx.listener(|this, event, window, cx| {
                this.drag_panel(event, window, cx);
            }))
            .when(!panel_fills_center, |center| center.child(editor_card))
            .when(panel_open && !panel_fills_center, |center| {
                center.child(self.render_panel_edge(palette, cx))
            })
            .when(panel_open, |center| {
                center.child(if panel_fills_center {
                    panel_card.flex_1()
                } else {
                    panel_card.h(px(panel_height)).flex_shrink_0()
                })
            });

        v_flex()
            .id("editor-view-root")
            .size_full()
            .relative()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &FindInFile, window, cx| {
                if let Some(code) = this.active_code_view(cx) {
                    this.show_center(cx);
                    code.update(cx, |code, cx| code.open_find(false, window, cx));
                }
            }))
            .on_drag_move::<SplitterDrag>(cx.listener(|this, event, _, cx| {
                this.drag_side_bar(event, cx);
            }))
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.finish_drag(cx);
            }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(TRAY_PAD_PX))
                    .when(side_bar_is_right, |row| row.flex_row_reverse())
                    .when(!show_status, |row| row.pb(px(TRAY_PAD_PX)))
                    .child(cached_unless_screen_reader(
                        self.rail.clone(),
                        side_bar,
                        window,
                    ))
                    .child(self.render_side_bar_edge(palette, cx))
                    .when(!chat_covers_code, |row| row.child(center))
                    .when(chat_mode == EditorChatPopoverMode::Docked, |row| {
                        row.child(
                            div()
                                .h_full()
                                .when_else(
                                    chat_covers_code,
                                    |side| side.flex_1().min_w_0(),
                                    |side| {
                                        side.w(px(EDITOR_CHAT_WIDTH + CARD_GAP_PX))
                                            .flex_shrink_0()
                                            .when_else(
                                                side_bar_is_right,
                                                |side| side.pr(px(CARD_GAP_PX)),
                                                |side| side.pl(px(CARD_GAP_PX)),
                                            )
                                    },
                                )
                                .child(self.review_popover.clone()),
                        )
                    }),
            )
            .children(status)
            .when(
                matches!(
                    chat_mode,
                    EditorChatPopoverMode::Floating | EditorChatPopoverMode::Pill
                ),
                |root| {
                    root.child(
                        div()
                            .absolute()
                            .bottom(px(44.0))
                            .when_else(
                                side_bar_is_right,
                                |chat| chat.left_4(),
                                |chat| chat.right_4(),
                            )
                            .child(self.review_popover.clone()),
                    )
                },
            )
            .children(file_menu)
            .children(self.render_side_menu(palette, window, cx))
            .children(self.render_close_question(palette, window, cx))
    }
}

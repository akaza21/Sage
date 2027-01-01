//! The Terminal's tabs in the strip of the Agent right pane: select, rename, drag and close.

use gpui::{
    ClickEvent, Context, Div, Empty, InteractiveElement as _, KeyDownEvent, ParentElement as _,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _};

use super::AgentRightPane;
use super::tab_pill::{tab_close_button, tab_pill_shell};
use sage_gpui_core::state::RightPaneLens;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};

#[derive(Clone, Copy)]
struct DraggedTerminal(usize);

pub(super) fn render_terminal_tab_pill(
    pane: &AgentRightPane,
    tab_id: usize,
    label: String,
    active: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let (renamed, rename_input) = pane.terminal_dock.read(cx).renaming_tab_state();
    let fg = if active { p.text_primary } else { p.text_muted };
    let tag = format!("rp-tab-term-{tab_id}");
    let name = if renamed == Some(tab_id) {
        let input = Input::new(&rename_input)
            .xsmall()
            .appearance(false)
            .bordered(false)
            .text_size(ui_px(12.0))
            .p_0();
        div()
            .w(px(110.0))
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key.eq_ignore_ascii_case("escape") {
                    pane.terminal_dock
                        .update(cx, |dock, cx| dock.cancel_rename_tab(window, cx));
                    cx.stop_propagation();
                }
            }))
            .child(input)
    } else {
        words(12.0, fg, label.clone()).flex_1().min_w_0().truncate()
    };
    let close = cx.listener(move |pane, _, _, cx| {
        pane.terminal_dock
            .update(cx, |dock, cx| dock.close_tab(tab_id, cx));
    });
    let focus = active.then_some(&pane.active_tab_focus);
    tab_pill_shell(&tag, &label, focus, 0, p)
        .on_drag(DraggedTerminal(tab_id), |_, _, _, cx| cx.new(|_| Empty))
        .on_drop(cx.listener(move |pane, dragged: &DraggedTerminal, _, cx| {
            pane.terminal_dock
                .update(cx, |dock, cx| dock.reorder_tab(dragged.0, tab_id, cx));
        }))
        .on_click(cx.listener(move |pane, click: &ClickEvent, window, cx| {
            pane.terminal_dock.update(cx, |dock, cx| {
                if click.click_count() >= 2 {
                    dock.start_rename_tab(tab_id, window, cx);
                } else {
                    dock.select_tab(tab_id, window, cx);
                }
            });
            pane.state.update(cx, |state, cx| {
                state.open_right_pane_lens(RightPaneLens::Terminal, cx);
            });
            pane.open_popover = None;
            cx.notify();
        }))
        .child(tinted_icon(IconName::SquareTerminal, 13.0, fg).flex_shrink_0())
        .child(name)
        .child(tab_close_button(&tag, active, p, close))
}

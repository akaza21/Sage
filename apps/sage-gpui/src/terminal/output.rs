//! Output tab of the Editor's bottom panel: the Git commands Sage ran, newest last.

use std::time::Duration;

use gpui::{
    Action, AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Stateful, Styled as _, Window,
    div, px, relative,
};
use gpui_component::h_flex;
use gpui_component::input::{Textarea, TextareaState};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_git::command_log;

use super::TerminalDock;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::{SegmentSize, ghost_icon_button, segment_pill};

const REFRESH_PAUSE: Duration = Duration::from_millis(500);
const LINE_HEIGHT_PX: f32 = 17.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = sage_output, no_json)]
pub enum OutputCommand {
    Toggle,
    Show,
    Clear,
}

impl TerminalDock {
    pub(crate) fn run_output_command(
        &mut self,
        command: &OutputCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if state.window_mode != WorkbenchWindowMode::Editor {
            return;
        }
        match command {
            OutputCommand::Clear => command_log::clear(),
            OutputCommand::Toggle if state.terminal_open && self.output_on_top() => {
                self.state.update(cx, |state, cx| {
                    state.terminal_open = false;
                    cx.notify();
                });
            }
            OutputCommand::Toggle | OutputCommand::Show => self.show_output(window, cx),
        }
    }

    pub(super) fn output_on_top(&self) -> bool {
        self.output_feed.is_some()
    }

    pub(super) fn panel_focus_handle(&self, cx: &App) -> FocusHandle {
        if self.output_on_top() {
            self.output.focus_handle(cx)
        } else {
            self.focus_handle.clone()
        }
    }

    pub(super) fn new_output(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("Git commands Sage runs appear here.")
        })
    }

    fn show_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.terminal_open = true;
            cx.notify();
        });
        let mut commands = command_log::subscribe();
        self.output_feed = Some(cx.spawn_in(window, async move |dock, cx| {
            loop {
                let text = {
                    let commands = commands.borrow_and_update();
                    let lines = commands.iter().map(ToString::to_string);
                    lines.collect::<Vec<_>>().join("\n")
                };
                let shown = dock.update_in(cx, |dock, window, cx| {
                    dock.output
                        .update(cx, |output, cx| fill(output, text, window, cx));
                });
                if shown.is_err() || commands.changed().await.is_err() {
                    return;
                }
                cx.background_executor().timer(REFRESH_PAUSE).await;
            }
        }));
        cx.defer_in(window, |dock, window, cx| {
            window.focus(&dock.panel_focus_handle(cx), cx);
        });
        cx.notify();
    }
}

fn fill(
    output: &mut TextareaState,
    text: String,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    if output.value() == text || (!text.is_empty() && !output.selected_value().is_empty()) {
        return;
    }
    let place = output.scroll_y_f64();
    let height = f64::from(f32::from(output.input_bounds().size.height));
    let at_end = output.content_height_f64() + place - height < f64::from(LINE_HEIGHT_PX);
    output.set_value(text, window, cx);
    output.set_scroll_y_f64(if at_end { f64::from(f32::MIN) } else { place }, cx);
}

pub(super) fn render_panel_tabs(
    on_top: bool,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> Div {
    let tab = |tab: Stateful<Div>| tab.h(px(24.0)).px(px(10.0)).text_size(px(13.0));
    h_flex()
        .flex_shrink_0()
        .gap(px(4.0))
        .child(
            tab(segment_pill(
                "panel-tab-output",
                "Output",
                None,
                on_top,
                SegmentSize::Regular,
                palette,
                cx.listener(|dock, _, window, cx| dock.show_output(window, cx)),
            ))
            .debug_selector(|| "panel-tab-output".to_owned()),
        )
        .child(
            tab(segment_pill(
                "panel-tab-terminal",
                "Terminal",
                None,
                !on_top,
                SegmentSize::Regular,
                palette,
                cx.listener(|dock, _, _, cx| {
                    dock.output_feed = None;
                    dock.pending_focus = true;
                    cx.notify();
                }),
            ))
            .debug_selector(|| "panel-tab-terminal".to_owned()),
        )
}

pub(super) fn render_output_actions(palette: SagePalette) -> Div {
    h_flex()
        .flex_1()
        .justify_end()
        .gap(px(4.0))
        .child(
            div()
                .px(px(6.0))
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .child("Git"),
        )
        .child(
            ghost_icon_button("output-clear", AssetIcon::Eraser, "Clear Output")
                .debug_selector(|| "output-clear".to_owned())
                .on_click(|_, window, cx| {
                    window.dispatch_action(OutputCommand::Clear.boxed_clone(), cx);
                }),
        )
}

pub(super) fn render_output(dock: &TerminalDock, palette: SagePalette) -> AnyElement {
    div()
        .debug_selector(|| "panel-output".to_owned())
        .flex_1()
        .min_h_0()
        .child(
            Textarea::new(&dock.output)
                .readonly(true)
                .appearance(false)
                .bordered(false)
                .h(relative(1.0))
                .aria_label("Git commands")
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .line_height(px(LINE_HEIGHT_PX))
                .text_color(palette.text_primary),
        )
        .into_any_element()
}

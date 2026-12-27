use std::time::Duration;

use gpui::{
    Action, AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, Stateful,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::h_flex;
use gpui_component::input::{Textarea, TextareaState};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_git::command_log;

use super::{BottomPanelTab, TerminalDock};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use crate::ui::{SegmentSize, panel_icon_button, segment_pill, words};

const REFRESH_PAUSE: Duration = Duration::from_millis(500);
const LINE_HEIGHT: f32 = 17.0;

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
        self.active_panel_tab == BottomPanelTab::Output
    }

    pub(super) fn panel_focus_handle(&self, cx: &App) -> FocusHandle {
        match self.active_panel_tab {
            BottomPanelTab::Output => self.output.focus_handle(cx),
            BottomPanelTab::Problems => self.problems.focus_handle(cx),
            BottomPanelTab::Terminal => self.focus_handle.clone(),
        }
    }

    pub(super) fn new_output(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("Git commands Sage runs appear here.")
        })
    }

    fn show_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_panel_tab = BottomPanelTab::Output;
        self.sync_problems_active(cx);
        self.state
            .update(cx, |state, cx| state.show_editor_panel(cx));
        self.focus_panel_soon(window, cx);
        cx.notify();
    }

    pub(super) fn focus_panel_soon(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |dock, window, cx| {
            window.focus(&dock.panel_focus_handle(cx), cx);
        });
    }

    pub(super) fn follow_git_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    let at_end =
        output.content_height_f64() + place - height < f64::from(f32::from(ui_px(LINE_HEIGHT)));
    output.set_value(text, window, cx);
    output.set_scroll_y_f64(if at_end { f64::from(f32::MIN) } else { place }, cx);
}

pub(super) fn render_panel_tabs(
    active_tab: BottomPanelTab,
    problem_count: usize,
    palette: SagePalette,
    cx: &mut Context<TerminalDock>,
) -> Div {
    let tab = |tab: Stateful<Div>| tab.h(px(24.0)).px(px(10.0)).text_size(ui_px(13.0));
    let badge_text = if problem_count > 99 {
        "99+".to_owned()
    } else {
        problem_count.to_string()
    };
    h_flex()
        .flex_shrink_0()
        .gap(px(4.0))
        .child(
            tab(segment_pill(
                "panel-tab-output",
                "Output",
                None,
                active_tab == BottomPanelTab::Output,
                SegmentSize::Regular,
                palette,
                cx.listener(|dock, _, window, cx| dock.show_output(window, cx)),
            ))
            .debug_selector(|| "panel-tab-output".to_owned()),
        )
        .child(
            tab(segment_pill(
                "panel-tab-problems",
                "Problems",
                None,
                active_tab == BottomPanelTab::Problems,
                SegmentSize::Regular,
                palette,
                cx.listener(|dock, _, window, cx| dock.show_problems(window, cx)),
            ))
            .debug_selector(|| "panel-tab-problems".to_owned())
            .when(problem_count > 0, |el| {
                el.child(
                    div()
                        .min_w(px(16.0))
                        .h(px(16.0))
                        .px(px(4.0))
                        .rounded_full()
                        .bg(palette.accent)
                        .text_color(palette.text_inverse)
                        .text_size(ui_px(10.0))
                        .line_height(ui_px(16.0))
                        .text_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(badge_text),
                )
            }),
        )
        .child(
            tab(segment_pill(
                "panel-tab-terminal",
                "Terminal",
                None,
                active_tab == BottomPanelTab::Terminal,
                SegmentSize::Regular,
                palette,
                cx.listener(|dock, _, _, cx| dock.show_terminal(cx)),
            ))
            .debug_selector(|| "panel-tab-terminal".to_owned()),
        )
}

pub(super) fn render_output_actions(palette: SagePalette) -> Div {
    h_flex()
        .flex_1()
        .justify_end()
        .gap(px(4.0))
        .child(words(12.0, palette.text_secondary, "Git").px(px(6.0)))
        .child(
            panel_icon_button("output-clear", AssetIcon::Eraser, "Clear Output")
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
                .text_size(ui_px(12.0))
                .line_height(ui_px(LINE_HEIGHT))
                .text_color(palette.text_primary),
        )
        .into_any_element()
}

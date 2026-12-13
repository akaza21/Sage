//! Paseo-inspired Transcript Display preferences card for `Settings -> Chats`:
//! tool turn collapse mode (`Collapsed` / `Grouped` / `Expanded`), auto-collapse completed
//! tool runs, reasoning block visibility/auto-expand, and conversation outline rail.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, prelude::FluentBuilder};
use gpui_component::v_flex;
use sage_workbench_store::{ToolTurnDisplay, TranscriptDisplayPrefs};

use super::SettingsView;
use super::ui::{
    divider, group_label, segment_pill, segmented_bar, setting_row, subcard, switch_control,
};
use crate::theme::SagePalette;

const TOOL_DISPLAY_MODES: &[(ToolTurnDisplay, &str, &str)] = &[
    (ToolTurnDisplay::Collapsed, "Collapsed", "collapsed"),
    (ToolTurnDisplay::Grouped, "Grouped", "grouped"),
    (ToolTurnDisplay::Expanded, "Expanded", "expanded"),
];

pub(super) fn render_transcript_display_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let prefs = view.transcript_display;

    v_flex()
        .gap_2()
        .child(group_label("TRANSCRIPT DISPLAY", palette))
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Tool Calls & Turns",
                    "Collapsed folds each completed turn into a summary row; Grouped condenses tool runs; Expanded shows every tool call inline.",
                    palette,
                    segmented_bar(palette).children(TOOL_DISPLAY_MODES.iter().copied().map(
                        |(mode, label, slug)| {
                            segment_pill(
                                format!("chats-tool-display-{slug}"),
                                label,
                                None,
                                prefs.tool_turn_display == mode,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    let mut next = this.transcript_display;
                                    next.tool_turn_display = mode;
                                    next.collapse_completed_tool_turns =
                                        mode == ToolTurnDisplay::Collapsed;
                                    this.set_transcript_display_prefs(next, cx);
                                }),
                            )
                        },
                    )),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Auto-Collapse Completed Tool Runs",
                    "Keep the active turn unfolded while streaming, then fold tool calls once the turn finishes.",
                    palette,
                    switch_control(
                        "chats-collapse-completed-turns",
                        prefs.collapse_completed_tool_turns,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            let mut next = this.transcript_display;
                            next.collapse_completed_tool_turns = !prefs.collapse_completed_tool_turns;
                            if !next.collapse_completed_tool_turns
                                && next.tool_turn_display == ToolTurnDisplay::Collapsed
                            {
                                next.tool_turn_display = ToolTurnDisplay::Grouped;
                            }
                            this.set_transcript_display_prefs(next, cx);
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Hide Thinking Blocks",
                    "Omit model reasoning and chain-of-thought blocks from chat transcripts.",
                    palette,
                    switch_control(
                        "chats-hide-thinking",
                        prefs.hide_thinking_blocks,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            let mut next = this.transcript_display;
                            next.hide_thinking_blocks = !prefs.hide_thinking_blocks;
                            this.set_transcript_display_prefs(next, cx);
                        }),
                    ),
                ))
                .when(!prefs.hide_thinking_blocks, |card| {
                    card.child(divider(palette)).child(setting_row(
                        "Auto-Expand Reasoning",
                        "Open thinking and reasoning blocks automatically instead of starting collapsed.",
                        palette,
                        switch_control(
                            "chats-auto-expand-reasoning",
                            prefs.auto_expand_reasoning,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                let mut next = this.transcript_display;
                                next.auto_expand_reasoning = !prefs.auto_expand_reasoning;
                                this.set_transcript_display_prefs(next, cx);
                            }),
                        ),
                    ))
                })
                .child(divider(palette))
                .child(setting_row(
                    "Conversation Outline Rail",
                    "Show a subtle turn-navigation outline rail on long conversations.",
                    palette,
                    switch_control(
                        "chats-outline-rail",
                        prefs.show_chat_outline,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            let mut next = this.transcript_display;
                            next.show_chat_outline = !prefs.show_chat_outline;
                            this.set_transcript_display_prefs(next, cx);
                        }),
                    ),
                )),
        )
        .into_any_element()
}

impl SettingsView {
    pub(super) fn set_transcript_display_prefs(
        &mut self,
        prefs: TranscriptDisplayPrefs,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            s.set_transcript_display(prefs, cx);
        });
        self.transcript_display = self.state.read(cx).transcript_display;
        cx.notify();
    }
}

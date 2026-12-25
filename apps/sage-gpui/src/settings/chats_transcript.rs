//! Transcript Display preferences card for `Settings -> Chats`:
//! tool turn collapse mode (`Collapsed` / `Grouped` / `Expanded`), auto-collapse completed
//! tool runs, reasoning block visibility/auto-expand, and conversation outline rail; plus the
//! Threads card (Overview open on launch, subagent open target).

use gpui::{AnyElement, Context, Div, IntoElement, ParentElement, prelude::FluentBuilder};
use sage_workbench_store::{SubagentOpenTarget, ToolTurnDisplay, TranscriptDisplayPrefs};

use super::SettingsView;
use super::ui::{
    SegmentSize, card_section, divider, linear_card, segment_pill, segmented_bar, setting_row,
    switch_row,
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

    let card = linear_card(palette)
        .child(setting_row(
            "Tool Calls & Turns",
            "Collapsed folds completed turns into a summary row; Grouped condenses runs; Expanded shows every call inline.",
            palette,
            segmented_bar(palette).children(TOOL_DISPLAY_MODES.iter().copied().map(
                |(mode, label, slug)| {
                    segment_pill(
                        format!("chats-tool-display-{slug}"),
                        label,
                        None,
                        prefs.tool_turn_display == mode,
                        SegmentSize::Regular,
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
        .child(display_switch(
            "chats-collapse-completed-turns",
            "Auto-Collapse Completed Tool Runs",
            "Keep the active turn unfolded while streaming, then fold tool calls once the turn finishes.",
            prefs.collapse_completed_tool_turns,
            |next, on| {
                next.collapse_completed_tool_turns = on;
                if !on && next.tool_turn_display == ToolTurnDisplay::Collapsed {
                    next.tool_turn_display = ToolTurnDisplay::Grouped;
                }
            },
            palette,
            cx,
        ))
        .child(divider(palette))
        .child(display_switch(
            "chats-hide-thinking",
            "Hide Thinking Blocks",
            "Omit model reasoning and chain-of-thought blocks from chat transcripts.",
            prefs.hide_thinking_blocks,
            |next, on| next.hide_thinking_blocks = on,
            palette,
            cx,
        ))
        .when(!prefs.hide_thinking_blocks, |card| {
            card.child(divider(palette)).child(display_switch(
                "chats-auto-expand-reasoning",
                "Auto-Expand Reasoning",
                "Open thinking and reasoning blocks automatically instead of starting collapsed.",
                prefs.auto_expand_reasoning,
                |next, on| next.auto_expand_reasoning = on,
                palette,
                cx,
            ))
        })
        .child(divider(palette))
        .child(display_switch(
            "chats-outline-rail",
            "Conversation Outline Rail",
            "Show a subtle turn-navigation outline rail on long conversations.",
            prefs.show_chat_outline,
            |next, on| next.show_chat_outline = on,
            palette,
            cx,
        ));

    card_section(
        "Transcript Display",
        Some("Choose how tool runs, reasoning blocks, and navigation rails appear in chats."),
        card,
        palette,
    )
    .into_any_element()
}

fn display_switch(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    on: bool,
    change: fn(&mut TranscriptDisplayPrefs, bool),
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let flip = cx.listener(move |this, _, _, cx| {
        let mut next = this.transcript_display;
        change(&mut next, !on);
        this.set_transcript_display_prefs(next, cx);
    });
    switch_row(id, label, description, on, palette, flip)
}

const SUBAGENT_TARGETS: &[(SubagentOpenTarget, &str, &str)] = &[
    (SubagentOpenTarget::RightPane, "Right pane", "right-pane"),
    (SubagentOpenTarget::Center, "Center", "center"),
];

pub(super) fn render_threads_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let prefs = view.state.read(cx).agent_panel_prefs;
    let card = linear_card(palette)
        .child(switch_row(
            "threads-overview-default-open",
            "Keep Overview Open on Launch",
            "Show the Overview panel beside the chat when Sage starts. Close it with its X or the titlebar toggle.",
            prefs.overview_default_open,
            palette,
            cx.listener(move |this, _, _, cx| {
                let mut next = prefs;
                next.overview_default_open = !prefs.overview_default_open;
                this.state.update(cx, |s, cx| s.set_agent_panel_prefs(next, cx));
                cx.notify();
            }),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Open Subagents In",
            "Right pane opens a closable Subagent tab beside the chat; Center replaces the chat with the subagent breadcrumb view.",
            palette,
            segmented_bar(palette).children(SUBAGENT_TARGETS.iter().copied().map(
                |(target, label, slug)| {
                    segment_pill(
                        format!("threads-subagent-target-{slug}"),
                        label,
                        None,
                        prefs.subagent_open_target == target,
                        SegmentSize::Regular,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            let mut next = prefs;
                            next.subagent_open_target = target;
                            this.state.update(cx, |s, cx| s.set_agent_panel_prefs(next, cx));
                            cx.notify();
                        }),
                    )
                },
            )),
        ));
    card_section(
        "Threads",
        Some("Choose how Overview and subagent transcripts open next to Agent chats."),
        card,
        palette,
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

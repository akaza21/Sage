//! Transcript Display preferences card for `Settings -> Chats`:
//! tool turn collapse mode (`Collapsed` / `Grouped` / `Expanded`), auto-collapse completed
//! tool runs, reasoning block visibility/auto-expand, and conversation outline rail; plus the
//! Threads card (Overview open on launch, subagent open target).

use gpui::{AnyElement, Context, IntoElement, ParentElement, prelude::FluentBuilder};
use sage_workbench_store::{SubagentOpenTarget, ToolTurnDisplay, TranscriptDisplayPrefs};

use super::SettingsView;
use super::ui::{
    SegmentSize, card_section, divider, linear_card, segment_pill, segmented_bar, setting_row,
    switch_control,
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
        ));

    card_section(
        "Transcript Display",
        Some("Choose how tool runs, reasoning blocks, and navigation rails appear in chats."),
        card,
        palette,
    )
    .into_any_element()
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
        .child(setting_row(
            "Keep Overview Open on Launch",
            crate::platform::label(
                "Show the Overview panel beside the chat when Sage starts. Close it with its X, the titlebar toggle, or Cmd+Alt+O.",
                "Show the Overview panel beside the chat when Sage starts. Close it with its X, the titlebar toggle, or Ctrl+Alt+O.",
            ),
            palette,
            switch_control(
                "threads-overview-default-open",
                prefs.overview_default_open,
                palette,
                cx.listener(move |this, _, _, cx| {
                    let mut next = prefs;
                    next.overview_default_open = !prefs.overview_default_open;
                    this.state.update(cx, |s, cx| s.set_agent_panel_prefs(next, cx));
                    cx.notify();
                }),
            ),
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

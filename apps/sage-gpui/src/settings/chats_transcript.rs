//! Transcript Display preferences card for `Settings -> Chats`:
//! tool turn collapse mode (`Collapsed` / `Grouped` / `Expanded`), auto-collapse completed
//! tool runs, reasoning block visibility/auto-expand, and conversation outline rail; plus the
//! Threads card (Overview open on launch, subagent open target).

use gpui::{ClickEvent, Context, Div};
use sage_workbench_store::{SubagentOpenTarget, ToolTurnDisplay, TranscriptDisplayPrefs};

use super::SettingsView;
use super::rows::{choice_row, rows_card, switch_row};
use super::ui::card_section;
use crate::theme::SagePalette;

const TOOL_DISPLAY_MODES: [(&str, &str, ToolTurnDisplay); 3] = [
    (
        "chats-tool-display-collapsed",
        "Collapsed",
        ToolTurnDisplay::Collapsed,
    ),
    (
        "chats-tool-display-grouped",
        "Grouped",
        ToolTurnDisplay::Grouped,
    ),
    (
        "chats-tool-display-expanded",
        "Expanded",
        ToolTurnDisplay::Expanded,
    ),
];
const SUBAGENT_TARGETS: [(&str, &str, SubagentOpenTarget); 2] = [
    (
        "threads-subagent-target-right-pane",
        "Right pane",
        SubagentOpenTarget::RightPane,
    ),
    (
        "threads-subagent-target-center",
        "Center",
        SubagentOpenTarget::Center,
    ),
];

pub(super) fn render_transcript_display_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let prefs = view.transcript_display;
    let switch = |id, title, detail, on, toggle: fn(&mut TranscriptDisplayPrefs)| {
        let on_click = cx.listener(move |this: &mut SettingsView, _: &ClickEvent, _, cx| {
            this.change_transcript_display(toggle, cx);
        });
        switch_row(id, title, detail, on, palette, on_click)
    };
    let mut rows = vec![
        choice_row(
            "Tool Calls & Turns",
            "Collapsed folds completed turns into a summary row; Grouped condenses runs; Expanded shows every call inline.",
            TOOL_DISPLAY_MODES,
            &prefs.tool_turn_display,
            palette,
            cx,
            |this, mode, _, cx| {
                this.change_transcript_display(
                    |p| {
                        p.tool_turn_display = mode;
                        p.collapse_completed_tool_turns = mode == ToolTurnDisplay::Collapsed;
                    },
                    cx,
                );
            },
        ),
        switch(
            "chats-collapse-completed-turns",
            "Auto-Collapse Completed Tool Runs",
            "Keep the active turn unfolded while streaming, then fold tool calls once the turn finishes.",
            prefs.collapse_completed_tool_turns,
            |p| {
                p.collapse_completed_tool_turns = !p.collapse_completed_tool_turns;
                if !p.collapse_completed_tool_turns
                    && p.tool_turn_display == ToolTurnDisplay::Collapsed
                {
                    p.tool_turn_display = ToolTurnDisplay::Grouped;
                }
            },
        ),
        switch(
            "chats-hide-thinking",
            "Hide Thinking Blocks",
            "Omit model reasoning and chain-of-thought blocks from chat transcripts.",
            prefs.hide_thinking_blocks,
            |p| p.hide_thinking_blocks = !p.hide_thinking_blocks,
        ),
    ];
    if !prefs.hide_thinking_blocks {
        rows.push(switch(
            "chats-auto-expand-reasoning",
            "Auto-Expand Reasoning",
            "Open thinking and reasoning blocks automatically instead of starting collapsed.",
            prefs.auto_expand_reasoning,
            |p| p.auto_expand_reasoning = !p.auto_expand_reasoning,
        ));
    }
    rows.push(switch(
        "chats-outline-rail",
        "Conversation Outline Rail",
        "Show a subtle turn-navigation outline rail on long conversations.",
        prefs.show_chat_outline,
        |p| p.show_chat_outline = !p.show_chat_outline,
    ));
    card_section(
        "Transcript Display",
        Some("Choose how tool runs, reasoning blocks, and navigation rails appear in chats."),
        rows_card(rows, palette),
        palette,
    )
}

pub(super) fn render_threads_card(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let prefs = view.state.read(cx).agent_panel_prefs;
    let rows = [
        switch_row(
            "threads-overview-default-open",
            "Keep Overview Open on Launch",
            "Show the Overview panel beside the chat when Sage starts. Close it with its X or the titlebar toggle.",
            prefs.overview_default_open,
            palette,
            cx.listener(move |this, _, _, cx| {
                let mut next = prefs;
                next.overview_default_open = !prefs.overview_default_open;
                this.state
                    .update(cx, |s, cx| s.set_agent_panel_prefs(next, cx));
            }),
        ),
        choice_row(
            "Open Subagents In",
            "Right pane opens a closable Subagent tab beside the chat; Center replaces the chat with the subagent breadcrumb view.",
            SUBAGENT_TARGETS,
            &prefs.subagent_open_target,
            palette,
            cx,
            move |this, target, _, cx| {
                let mut next = prefs;
                next.subagent_open_target = target;
                this.state
                    .update(cx, |s, cx| s.set_agent_panel_prefs(next, cx));
            },
        ),
    ];
    card_section(
        "Threads",
        Some("Choose how Overview and subagent transcripts open next to Agent chats."),
        rows_card(rows, palette),
        palette,
    )
}

impl SettingsView {
    fn change_transcript_display(
        &mut self,
        change: impl FnOnce(&mut TranscriptDisplayPrefs),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.transcript_display;
        change(&mut next);
        self.state
            .update(cx, |s, cx| s.set_transcript_display(next, cx));
        self.transcript_display = self.state.read(cx).transcript_display;
        cx.notify();
    }
}

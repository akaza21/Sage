//! Pill view, context-chip strip, and turn summary helpers for `ReviewPopover`.

use gpui::{AnyElement, App, Entity, div, prelude::*, px};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_acp_store::{ItemContent, TextRole};
use sage_ui_model::{EditorChatPopoverMode, EditorReviewIntent};

use crate::state::{ComposerContextChip, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

pub(super) struct TurnSummary {
    pub(super) prompt: Option<String>,
    pub(super) reply: String,
}

pub(super) fn render_pill(
    state: &Entity<WorkbenchState>,
    title: String,
    palette: SagePalette,
) -> AnyElement {
    let (st_expand, st_close) = (state.clone(), state.clone());
    h_flex()
        .occlude()
        .px_3()
        .py_1p5()
        .gap_2()
        .rounded_full()
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .child(
            h_flex()
                .id("rev-pill-expand")
                .gap_1p5()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    st_expand.update(cx, |st, cx| {
                        st.dispatch_review_intent(EditorReviewIntent::TogglePopover, cx)
                    });
                })
                .child(
                    Icon::new(IconName::Bot)
                        .xsmall()
                        .text_color(palette.accent_text),
                )
                .child(
                    div()
                        .max_w(px(180.0))
                        .text_xs()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(title),
                ),
        )
        .child(
            ghost_icon_button("rev-pill-close", IconName::Close, "Close review").on_click(
                move |_, _, cx| {
                    set_popover_mode(&st_close, EditorChatPopoverMode::Closed, cx);
                },
            ),
        )
        .into_any_element()
}

pub(super) fn render_chip_strip(
    state: &Entity<WorkbenchState>,
    chat_id: &str,
    chips: Vec<ComposerContextChip>,
    palette: SagePalette,
) -> Option<AnyElement> {
    if chips.is_empty() {
        return None;
    }
    let st_ref = state.clone();
    Some(
        h_flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .pt_1p5()
            .children(chips.into_iter().enumerate().map(|(i, chip)| {
                let st_rm = st_ref.clone();
                let cid = chat_id.to_owned();
                let chip_id = chip.id;
                h_flex()
                    .px_2()
                    .py(px(2.0))
                    .gap_1()
                    .rounded_full()
                    .bg(palette.accent_surface)
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.accent_text)
                            .truncate()
                            .max_w(px(220.0))
                            .child(chip.label),
                    )
                    .child(
                        ghost_icon_button(
                            ("rev-chip-rm", i),
                            IconName::Close,
                            "Remove file from review",
                        )
                        .on_click(move |_, _, cx| {
                            st_rm.update(cx, |s, cx| {
                                s.remove_context_chip(&cid, &chip_id, cx);
                            });
                        }),
                    )
            }))
            .into_any_element(),
    )
}

pub(super) fn compose_with_chips(body: &str, chips: &[ComposerContextChip]) -> String {
    let mut parts: Vec<String> = chips
        .iter()
        .filter_map(|c| {
            if let Some(meta) = &c.citation {
                let formatted = crate::state::format_citation_payload(meta);
                (!formatted.is_empty()).then_some(formatted)
            } else {
                Some(format!("[Context: {}]\n{}", c.label, c.payload))
            }
        })
        .collect();
    if !body.is_empty() {
        parts.push(body.to_owned());
    }
    parts.join("\n\n")
}

pub(super) fn set_popover_mode(
    state: &Entity<WorkbenchState>,
    popover_mode: EditorChatPopoverMode,
    cx: &mut App,
) {
    state.update(cx, |st, cx| {
        st.dispatch_review_intent(EditorReviewIntent::SetPopoverMode { popover_mode }, cx);
    });
}

pub(super) fn resolve_chat_title(st: &WorkbenchState, chat_id: &str) -> String {
    if let Some(loaded) = st.chat_pages.get(chat_id) {
        let title = loaded.page.title.as_str().trim();
        if !title.is_empty() {
            return title.to_owned();
        }
    }
    st.projects
        .iter()
        .flat_map(|p| &p.rail_chats)
        .find(|c| c.id == chat_id)
        .map(|c| c.title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Review Chat".into())
}

pub(super) fn resolve_latest_turn_summary(st: &WorkbenchState, chat_id: &str) -> TurnSummary {
    let Some(loaded) = st.chat_pages.get(chat_id) else {
        return TurnSummary {
            prompt: None,
            reply: "No loaded turn summary yet.".into(),
        };
    };
    let Some(turn) = loaded.page.turns.as_slice().first() else {
        return TurnSummary {
            prompt: None,
            reply: "Chat has no turns yet.".into(),
        };
    };
    let (mut prompt, mut reply) = (None, None);
    for item in turn.items.as_slice() {
        match &item.content {
            ItemContent::UserPrompt { text }
            | ItemContent::Text {
                role: TextRole::User,
                text,
                ..
            } => prompt = Some(truncate_chars(text.as_str(), 180)),
            ItemContent::Text {
                role: TextRole::Assistant,
                text,
                ..
            } => reply = Some(truncate_chars(text.as_str(), 420)),
            ItemContent::Error { message, .. } if reply.is_none() => {
                reply = Some(format!("Error: {}", truncate_chars(message.as_str(), 240)));
            }
            _ => {}
        }
    }
    let reply = reply.unwrap_or_else(|| {
        if loaded.view.turns.first().is_some_and(|t| t.running) {
            "Agent is working on this turn…".into()
        } else {
            "Latest turn completed with file changes.".into()
        }
    });
    TurnSummary { prompt, reply }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

//! Chat Artifacts view (plans, Mermaid diagrams, markdown documents, and extension notes).

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::text::TextView;
use gpui_component::{IconName, h_flex, v_flex};
use sage_acp_store::{ItemContent, PlanEntryState, TextRole};

use crate::mermaid::{
    MarkdownSegment, has_mermaid_blocks, render_markdown_with_mermaid, render_mermaid_card,
    split_mermaid_blocks,
};
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::{AgentRightPane, empty_state};

const MAX_ARTIFACTS: usize = 40;

pub(super) struct ChatArtifact {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) kind: &'static str,
    pub(super) lang: &'static str,
    pub(super) markdown: String,
}

pub(super) fn render_artifacts(
    pane: &AgentRightPane,
    loaded: Option<&LoadedChat>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let artifacts = loaded.map(collect_artifacts).unwrap_or_default();
    let Some(sel) = pane
        .selected_artifact_id
        .as_deref()
        .and_then(|id| artifacts.iter().find(|a| a.id == id))
        .or_else(|| artifacts.last())
    else {
        return empty_state(
            IconName::LayoutDashboard,
            "Plans, diagrams, and markdown artifacts will appear here.",
            p,
        )
        .into_any_element();
    };

    let mut list = v_flex()
        .id("rp-art-list")
        .max_h(px(150.0))
        .flex_shrink_0()
        .border_b_1()
        .border_color(p.hairline)
        .p(px(6.0))
        .gap(px(2.0))
        .overflow_y_scrollbar();

    for art in &artifacts {
        let is_sel = art.id == sel.id;
        let ent = cx.entity();
        let aid = art.id.clone();
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("rp-art-{}", art.id)))
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(p.row_selected))
                .hover(|h| h.bg(p.row_hover))
                .on_click(move |_, _, cx| {
                    ent.update(cx, |t, cx| {
                        t.selected_artifact_id = Some(aid.clone());
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent_text)
                        .child(art.kind),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(p.text_primary)
                        .child(art.title.clone()),
                ),
        );
    }

    v_flex()
        .flex_1()
        .min_h_0()
        .child(list)
        .child(
            div()
                .id("rp-artifact-preview")
                .flex_1()
                .min_h_0()
                .p(px(12.0))
                .text_xs()
                .text_color(p.text_primary)
                .overflow_y_scrollbar()
                .child(render_artifact_body(sel, pane.state.clone(), p)),
        )
        .into_any_element()
}

fn render_artifact_body(
    sel: &ChatArtifact,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    if sel.lang == "mermaid" {
        let src_box = v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(p.hairline)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_muted)
                    .child("Mermaid source"),
            )
            .child(
                div()
                    .w_full()
                    .p(px(10.0))
                    .bg(p.card)
                    .font_family(MONO_FONT_FAMILY)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(sel.markdown.trim().to_owned()),
            );
        return v_flex()
            .w_full()
            .gap(px(12.0))
            .child(render_mermaid_card(
                format!("rp-art-mmd-{}", sel.id),
                &sel.markdown,
                state,
                p,
            ))
            .child(src_box)
            .into_any_element();
    }

    if sel.markdown.contains("```") {
        let segs = split_mermaid_blocks(&sel.markdown);
        if has_mermaid_blocks(&segs) {
            return render_markdown_with_mermaid(
                &format!("rp-art-md-{}", sel.id),
                segs,
                None,
                (false, false),
                state,
                p,
            );
        }
    }
    TextView::markdown(
        SharedString::from(format!("rp-art-md-{}", sel.id)),
        sel.markdown.clone(),
    )
    .selectable(true)
    .into_any_element()
}

pub(super) fn collect_artifacts(loaded: &LoadedChat) -> Vec<ChatArtifact> {
    let mut out = Vec::new();
    'turns: for (t_idx, turn) in loaded.page.turns.as_slice().iter().enumerate().rev() {
        for item in turn.items.as_slice().iter().rev() {
            if out.len() >= MAX_ARTIFACTS {
                break 'turns;
            }
            match &item.content {
                ItemContent::Plan { entries } if !entries.is_empty() => {
                    let mut md = String::from("### Plan\n\n");
                    for entry in entries.as_slice() {
                        let mark = match entry.state {
                            PlanEntryState::Completed => "x",
                            PlanEntryState::InProgress => "-",
                            PlanEntryState::Failed => "!",
                            _ => " ",
                        };
                        md.push_str(&format!("- [{mark}] {}\n", entry.label.as_str()));
                    }
                    let count = entries.as_slice().len();
                    out.push(ChatArtifact {
                        id: item.id.as_str().to_owned(),
                        title: format!("Turn {} Plan ({count} steps)", t_idx + 1),
                        kind: "Plan",
                        lang: "markdown",
                        markdown: md,
                    });
                }
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text,
                } => {
                    let raw = text.as_str();
                    let mut diagrams = Vec::new();
                    let mut has_prose = false;
                    if raw.contains("```") {
                        for seg in split_mermaid_blocks(raw) {
                            match seg {
                                MarkdownSegment::Mermaid(src) => diagrams.push(src),
                                MarkdownSegment::Prose(p_txt) if !p_txt.trim().is_empty() => {
                                    has_prose = true;
                                }
                                MarkdownSegment::Prose(_) => {}
                            }
                        }
                    } else {
                        has_prose = !raw.trim().is_empty();
                    }
                    let is_doc = raw.contains("```")
                        || raw.starts_with('#')
                        || raw.contains("\n#")
                        || raw.len() >= 180;
                    if is_doc && (diagrams.is_empty() || has_prose) {
                        let title = raw
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .map(|l| l.trim().trim_start_matches('#').trim())
                            .filter(|l| !l.is_empty())
                            .unwrap_or("Markdown response")
                            .chars()
                            .take(48)
                            .collect();
                        out.push(ChatArtifact {
                            id: item.id.as_str().to_owned(),
                            title,
                            kind: "Doc",
                            lang: "markdown",
                            markdown: raw.to_owned(),
                        });
                    }
                    for (mmd_idx, src) in diagrams.into_iter().enumerate().rev() {
                        if out.len() >= MAX_ARTIFACTS {
                            break 'turns;
                        }
                        out.push(ChatArtifact {
                            id: format!("{}-mmd-{mmd_idx}", item.id.as_str()),
                            title: mermaid_artifact_title(&src, t_idx + 1),
                            kind: "Diagram",
                            lang: "mermaid",
                            markdown: src,
                        });
                    }
                }
                ItemContent::ExtensionMessage { label, text, .. } => {
                    let raw = text.as_str();
                    let lang = if looks_like_mermaid(raw) {
                        "mermaid"
                    } else {
                        "markdown"
                    };
                    out.push(ChatArtifact {
                        id: item.id.as_str().to_owned(),
                        title: label.as_str().to_owned(),
                        kind: if lang == "mermaid" { "Diagram" } else { "Note" },
                        lang,
                        markdown: raw.to_owned(),
                    });
                }
                _ => {}
            }
        }
    }
    out.reverse();
    out
}

fn mermaid_artifact_title(src: &str, turn_num: usize) -> String {
    let first = src
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("mermaid");
    let label = match first {
        "flowchart" | "graph" => "Flowchart",
        "sequenceDiagram" => "Sequence",
        "stateDiagram" | "stateDiagram-v2" => "State",
        _ => "Mermaid",
    };
    format!("Turn {turn_num} {label}")
}

fn looks_like_mermaid(raw: &str) -> bool {
    let first = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("");
    matches!(
        first,
        "flowchart" | "graph" | "sequenceDiagram" | "stateDiagram" | "stateDiagram-v2"
    )
}

//! Editorial Markdown artifact viewer and pure heading extractor for TOC outline popovers.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, ViewElement, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::super::card::copy_toast;
use super::super::export::{export_raw_bytes, sanitize_filename_stem};
use super::super::markdown::render_markdown_with_mermaid;
use super::super::split_mermaid_blocks;
use crate::popover::{PopoverDismissRegistry, popover_surface, render_anchored_popover};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub const MAX_TOC_HEADINGS: usize = 200;

/// Extracted Markdown heading entry for Table of Contents outlines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocHeading {
    pub level: u8,
    pub text: String,
    pub slug: String,
    pub line: usize,
}

/// Extracts ATX Markdown headings (`#`..`######`) while ignoring headings inside fenced code blocks.
pub fn extract_markdown_toc(markdown: &str) -> Vec<TocHeading> {
    let mut out = Vec::new();
    let mut slug_counts: HashMap<String, usize> = HashMap::new();
    let mut active_fence: Option<(char, usize)> = None;

    for (idx, raw_line) in markdown.lines().enumerate() {
        let trimmed = raw_line.trim();
        if let Some((fch, flen)) = active_fence {
            if trimmed.len() >= flen && trimmed.chars().all(|c| c == fch) {
                active_fence = None;
            }
            continue;
        }
        if let Some((fch, flen)) = parse_fence_open(trimmed) {
            active_fence = Some((fch, flen));
            continue;
        }
        if let Some((level, raw_title)) = parse_atx_heading(trimmed) {
            let clean = strip_inline_md(raw_title);
            if clean.is_empty() {
                continue;
            }
            let base = slugify_heading(&clean);
            let count = slug_counts.entry(base.clone()).or_insert(0);
            let slug = if *count == 0 {
                base
            } else {
                format!("{base}-{}", *count)
            };
            *count += 1;
            out.push(TocHeading {
                level,
                text: clean,
                slug,
                line: idx + 1,
            });
            if out.len() >= MAX_TOC_HEADINGS {
                break;
            }
        }
    }
    out
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next().filter(|&c| c == '`' || c == '~')?;
    let count = trimmed.chars().take_while(|&c| c == first).count();
    (count >= 3).then_some((first, count))
}

fn parse_atx_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    (!title.is_empty()).then_some((hashes as u8, title))
}

fn strip_inline_md(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '['
            && let Some(close_b) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let after_b = i + 1 + close_b + 1;
            if chars.get(after_b) == Some(&'(')
                && let Some(close_p) = chars[after_b + 1..].iter().position(|&c| c == ')')
            {
                for &c in &chars[i + 1..i + 1 + close_b] {
                    if !matches!(c, '*' | '_' | '`') {
                        s.push(c);
                    }
                }
                i = after_b + 1 + close_p + 1;
                continue;
            }
        }
        if !matches!(chars[i], '*' | '_' | '`') {
            s.push(chars[i]);
        }
        i += 1;
    }
    s.trim().to_owned()
}

fn slugify_heading(text: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let clean = slug.trim_matches('-');
    if clean.is_empty() {
        "section".to_owned()
    } else {
        clean.to_owned()
    }
}

#[derive(Default)]
struct MarkdownViewerState {
    toc_open: bool,
}

struct MarkdownViewerView {
    id: String,
    title: String,
    source: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for MarkdownViewerView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.palette;
        let id = self.id;
        let ms = window.use_keyed_state(
            SharedString::from(format!("md-viewer-state-{id}")),
            cx,
            |_, _| MarkdownViewerState::default(),
        );
        let toc_open = ms.read(cx).toc_open;
        let headings = extract_markdown_toc(&self.source);
        let segs = split_mermaid_blocks(&self.source);
        let (copy_src, copy_wb) = (self.source.clone(), self.state.clone());
        let (exp_src, exp_title, exp_wb) = (self.source, self.title, self.state.clone());

        let toc_pop_id = format!("md-toc-{id}");
        let toc_pop_btn_id = toc_pop_id.clone();
        let ms_btn = ms.clone();
        let toc_btn = (!headings.is_empty()).then(|| {
            Button::new(SharedString::from(format!("{id}-md-toc")))
                .xsmall()
                .ghost()
                .label(format!("Outline ({})", headings.len()))
                .tooltip("Toggle Table of Contents")
                .on_click(move |_, win, cx| {
                    ms_btn.update(cx, |s, cx| {
                        s.toc_open = PopoverDismissRegistry::should_open_on_toggle(
                            &toc_pop_btn_id,
                            s.toc_open,
                            win,
                            cx,
                        );
                        cx.notify();
                    });
                })
        });

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .bg(p.subcard)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(p.row_selected)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.accent_text)
                    .child("Markdown"),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .when_some(toc_btn, |r, b| r.child(b))
                    .child(
                        Button::new(SharedString::from(format!("{id}-md-copy")))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("Copy Markdown")
                            .on_click(move |_, _, cx| {
                                copy_toast(
                                    copy_src.clone(),
                                    "Copied Markdown",
                                    copy_wb.clone(),
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-md-exp")))
                            .xsmall()
                            .ghost()
                            .label("Export")
                            .tooltip("Export .md file")
                            .on_click(move |_, window, cx| {
                                let name = format!("{}.md", sanitize_filename_stem(&exp_title));
                                export_raw_bytes(
                                    exp_src.as_bytes().to_vec(),
                                    &name,
                                    "Markdown",
                                    exp_wb.clone(),
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );

        let toc_popover = (toc_open && !headings.is_empty()).then(|| {
            let ms_close = ms.clone();
            let ms_dismiss = ms.clone();
            let mut list = v_flex()
                .id(SharedString::from(format!("{id}-toc-list")))
                .max_h(px(240.0))
                .gap(px(2.0))
                .overflow_y_scrollbar();
            for (idx, h) in headings.iter().enumerate() {
                let indent = f32::from(h.level.saturating_sub(1)) * 10.0;
                let (ms_row, st_row, h_text, h_line) =
                    (ms.clone(), self.state.clone(), h.text.clone(), h.line);
                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("{id}-toc-item-{idx}")))
                        .pl(px(6.0 + indent))
                        .pr(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .gap(px(6.0))
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(p.row_hover))
                        .on_click(move |_, _, cx| {
                            ms_row.update(cx, |s, cx| {
                                s.toc_open = false;
                                cx.notify();
                            });
                            st_row.update(cx, |s, cx| {
                                s.push_toast(format!("Section L{h_line}: {h_text}"), false);
                                cx.notify();
                            });
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(if h.level <= 2 {
                                    p.text_primary
                                } else {
                                    p.text_secondary
                                })
                                .child(h.text.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(p.text_dim)
                                .child(format!("L{}", h.line)),
                        ),
                );
            }
            let card = popover_surface(&p)
                .w(px(240.0))
                .p(px(8.0))
                .gap(px(6.0))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_muted)
                                .child("Table of Contents"),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id}-toc-close")))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Close)
                                .on_click(move |_, _, cx| {
                                    ms_close.update(cx, |s, cx| {
                                        s.toc_open = false;
                                        cx.notify();
                                    });
                                }),
                        ),
                )
                .child(list)
                .into_any_element();
            let anchor = div().absolute().top(px(40.0)).right(px(10.0));
            render_anchored_popover(
                toc_pop_id,
                anchor,
                card,
                move |cx| {
                    ms_dismiss.update(cx, |s, cx| {
                        if std::mem::take(&mut s.toc_open) {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                },
                cx,
            )
        });

        let body = div()
            .w_full()
            .p(px(14.0))
            .child(render_markdown_with_mermaid(
                &format!("{id}-md"),
                segs,
                None,
                None,
                crate::agent::chat_pane::selectable_md::SelectionScope::ArtifactPane,
                self.state,
                &p,
            ));

        v_flex()
            .relative()
            .w_full()
            .rounded(px(10.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(header)
            .child(body)
            .when_some(toc_popover, |d, pop| d.child(pop))
    }
}

/// Renders an editorial Markdown artifact viewer with optional TOC outline popover.
pub fn render_markdown_viewer(
    id: impl Into<String>,
    title: impl Into<String>,
    source: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    ViewElement::new(MarkdownViewerView {
        id: id.into(),
        title: title.into(),
        source: source.to_owned(),
        state,
        palette: *p,
    })
    .into_any_element()
}

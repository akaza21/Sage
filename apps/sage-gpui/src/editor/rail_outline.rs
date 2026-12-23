//! Async document outline symbol loader for Pure Editor Mode.
//!
//! Reads the active file and extracts symbols on `cx.background_executor().spawn(...)`
//! so zero disk I/O runs on the GPUI render thread. Clicking a symbol emits
//! `EditorRailEvent::JumpToLine` to navigate the active editor buffer.

use gpui::{AnyElement, Context, Entity, Task, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::{EditorRail, EditorRailEvent, active_tab_project_resource};
use super::rail_rows::pane_header;
use crate::ui::ghost_icon_button;

const MAX_OUTLINE_SYMBOLS: usize = 300;

struct OutlineSymbol {
    kind: &'static str,
    label: String,
    line: usize,
}

pub(super) struct OutlineState {
    open: bool,
    outline_key: Option<(String, String, String, u64)>,
    symbols: Vec<OutlineSymbol>,
    loading: bool,
    outline_task: Option<Task<()>>,
}

impl OutlineState {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            outline_key: None,
            symbols: Vec::new(),
            loading: false,
            outline_task: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.outline_key = None;
        self.symbols.clear();
        self.loading = false;
        self.outline_task = None;
    }

    pub(super) fn refresh_if_needed(
        &mut self,
        state: &Entity<WorkbenchState>,
        force: bool,
        cx: &mut Context<EditorRail>,
    ) {
        if !self.open {
            return;
        }
        let (active_tab, save_rev, runtime) = {
            let st = state.read(cx);
            (
                active_tab_project_resource(st),
                st.editor_save_revision,
                st.runtime.clone(),
            )
        };
        let next_key = active_tab.as_ref().map(|(pid, r)| {
            (
                pid.clone(),
                r.root_id.clone(),
                r.relative_path.clone(),
                save_rev,
            )
        });
        if !force && next_key == self.outline_key {
            return;
        }
        let path_changed = match (&self.outline_key, &next_key) {
            (Some((p1, r1, f1, _)), Some((p2, r2, f2, _))) => p1 != p2 || r1 != r2 || f1 != f2,
            _ => true,
        };
        self.outline_key = next_key.clone();
        self.outline_task = None;
        if path_changed {
            self.symbols.clear();
        }
        let Some((pid, res)) = active_tab else {
            self.loading = false;
            return;
        };
        self.loading = true;
        self.outline_task = Some(cx.spawn(async move |this, cx| {
            let symbols = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .read_text_file(&pid, &res)
                        .ok()
                        .map(|file| extract_outline_symbols(&file.content, &res.relative_path))
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                if rail.outline.outline_key == next_key {
                    rail.outline.symbols = symbols;
                    rail.outline.loading = false;
                    rail.outline.outline_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn render(&self, palette: SagePalette, cx: &mut Context<EditorRail>) -> AnyElement {
        let open = self.open;
        let header = h_flex()
            .child(
                pane_header("rail-pane-outline", "Outline", open, palette)
                    .mx_0()
                    .flex_1()
                    .min_w_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.outline.open = !this.outline.open;
                        this.outline.refresh_if_needed(&this.state, false, cx);
                        cx.notify();
                    })),
            )
            .when(open, |header| {
                header.child(
                    ghost_icon_button(
                        "rail-outline-refresh",
                        AssetIcon::RefreshCw,
                        "Refresh outline",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.outline.refresh_if_needed(&this.state, true, cx);
                        cx.notify();
                    })),
                )
            });
        let body: AnyElement = if self.loading && self.symbols.is_empty() {
            div()
                .p_3()
                .child(crate::loading::render_list_skeleton(
                    "outline-loading-skeleton",
                    5,
                    palette,
                    true,
                ))
                .into_any_element()
        } else if self.symbols.is_empty() {
            div()
                .p_3()
                .text_xs()
                .text_color(palette.text_muted)
                .child("Open a source file to inspect symbols.")
                .into_any_element()
        } else {
            let rows = self.symbols.iter().enumerate().map(|(idx, sym)| {
                let line = sym.line;
                h_flex()
                    .id(("outline-sym", idx))
                    .debug_selector(move || format!("outline-sym-L{line}"))
                    .h(px(24.0))
                    .mx(px(4.0))
                    .px_2()
                    .rounded(px(6.0))
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.row_hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(EditorRailEvent::JumpToLine(line));
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.accent_text)
                                    .flex_shrink_0()
                                    .child(sym.kind),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(sym.label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_dim)
                            .flex_shrink_0()
                            .child(format!("L{line}")),
                    )
            });
            v_flex()
                .flex_1()
                .min_h_0()
                .py_1()
                .gap(px(1.0))
                .children(rows)
                .overflow_y_scrollbar()
                .id("rail-outline-scroll")
                .into_any_element()
        };
        v_flex()
            .min_h_0()
            .mx(px(4.0))
            .pt(px(2.0))
            .border_t_1()
            .border_color(palette.hairline)
            .when(open, |pane| pane.flex_1())
            .child(header)
            .when(open, |pane| pane.child(body))
            .into_any_element()
    }
}

fn extract_outline_symbols(content: &str, relative_path: &str) -> Vec<OutlineSymbol> {
    const CODE_PATTERNS: &[(&str, &str)] = &[
        ("pub(crate) fn ", "fn"),
        ("pub(super) fn ", "fn"),
        ("pub async fn ", "fn"),
        ("pub fn ", "fn"),
        ("async fn ", "fn"),
        ("fn ", "fn"),
        ("pub struct ", "struct"),
        ("struct ", "struct"),
        ("pub enum ", "enum"),
        ("enum ", "enum"),
        ("pub trait ", "trait"),
        ("trait ", "trait"),
        ("impl ", "impl"),
        ("export async function ", "fn"),
        ("export function ", "fn"),
        ("export class ", "class"),
        ("export ", "export"),
        ("async function ", "fn"),
        ("function ", "fn"),
        ("class ", "class"),
        ("async def ", "def"),
        ("def ", "def"),
    ];
    const MD_PATTERNS: &[(&str, &str)] = &[
        ("###### ", "h6"),
        ("##### ", "h5"),
        ("#### ", "h4"),
        ("### ", "h3"),
        ("## ", "h2"),
        ("# ", "h1"),
    ];
    let is_markdown = std::path::Path::new(relative_path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md")
                || ext.eq_ignore_ascii_case("mdx")
                || ext.eq_ignore_ascii_case("markdown")
        });
    let patterns = if is_markdown {
        MD_PATTERNS
    } else {
        CODE_PATTERNS
    };
    let mut out = Vec::new();
    let mut in_fence = false;
    for (idx, line) in content.lines().enumerate() {
        if out.len() >= MAX_OUTLINE_SYMBOLS {
            break;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some((prefix, kind)) = patterns.iter().find(|(p, _)| trimmed.starts_with(p)) {
            let raw = trimmed[prefix.len()..].trim();
            let label: String = if kind.starts_with('h') {
                raw.trim_end_matches('#').trim().chars().take(64).collect()
            } else {
                raw.split(['{', '(', ';', ':'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(64)
                    .collect()
            };
            if !label.is_empty() {
                out.push(OutlineSymbol {
                    kind,
                    label,
                    line: idx + 1,
                });
            }
        }
    }
    out
}

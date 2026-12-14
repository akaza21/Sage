//! File preview tab chrome bar and body dispatch (`F2`, `F3`).

use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_domain::resource::ResourceRef;

use crate::editor::image_tab::image_format_for_path;
use crate::file_icons::render_file_icon;
use crate::theme::SagePalette;

use super::file_peek_body::{
    render_highlighted_source, render_image_peek, render_markdown_preview,
    render_unpreviewable_card,
};
use super::file_peek_menus::{render_open_file_empty, render_open_menu};
use super::header_model::is_svg_path;
use super::{AgentRightPane, FilePeekContent, notice_row};

/// Returns `true` only when `res` has an active Git diff in its matching repository root (`S-138`).
pub fn file_preview_has_changes(
    roots: &[sage_domain::repository::RootRepositoryStatus],
    res: &ResourceRef,
) -> bool {
    let target = res.relative_path.replace('\\', "/");
    roots.iter().any(|r| {
        r.changes.iter().any(|ch| {
            ch.resource.root_id == res.root_id
                && ch.resource.relative_path.replace('\\', "/") == target
        })
    })
}

pub(super) fn is_markdown_path(path: &str) -> bool {
    matches!(
        path.rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref(),
        Some("md" | "markdown" | "mdx")
    )
}

pub(super) fn sync_target_line_scroll(pane: &mut AgentRightPane, cx: &Context<AgentRightPane>) {
    let target = {
        let s = pane.state.read(cx);
        s.right_pane_file
            .as_ref()
            .zip(s.right_pane_file_line)
            .map(|(res, line)| (res.relative_path.clone(), line))
    };
    let Some((path, line)) = target else {
        pane.file_scrolled_line = None;
        return;
    };
    if pane.file_scrolled_line.as_ref() == Some(&(path.clone(), line)) {
        return;
    }
    let has_lines = matches!(
        pane.file_cache.as_ref().map(|(_, r)| r),
        Some(Ok(FilePeekContent::Text { .. }))
            | Some(Ok(FilePeekContent::Image {
                svg_lines: Some(_),
                ..
            }))
    );
    if has_lines {
        pane.file_peek_scroll
            .scroll_to_item(line.saturating_sub(1), gpui::ScrollStrategy::Center);
        pane.file_scrolled_line = Some((path, line));
    }
}

pub(super) fn render_file_peek(
    pane: &AgentRightPane,
    resource: Option<&ResourceRef>,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let tree_el = pane
        .file_tree
        .open
        .then(|| pane.file_tree.render(pane, resource, p, cx));
    let main_area = match resource {
        Some(res) => render_selected_file(pane, res, p, cx),
        None => render_open_file_empty(pane, p, cx),
    };
    h_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(main_area)
        .when_some(tree_el, |row, tree| row.child(tree))
        .into_any_element()
}

fn render_selected_file(
    pane: &AgentRightPane,
    res: &ResourceRef,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let project_name = pane
        .state
        .read(cx)
        .active_project
        .as_ref()
        .map(|pr| pr.name.clone())
        .unwrap_or_default();
    let breadcrumb = if project_name.is_empty() {
        res.relative_path.replace('/', " / ")
    } else {
        format!("{project_name} / {}", res.relative_path.replace('/', " / "))
    };
    let is_md = is_markdown_path(&res.relative_path);
    let is_svg = is_svg_path(&res.relative_path);
    let renderable = is_md || is_svg;
    let is_image = image_format_for_path(&res.relative_path).is_some();
    let target_line = pane.state.read(cx).right_pane_file_line;
    let viewing_source = pane.file_view_source || target_line.is_some();
    let wrapped = pane.file_word_wrap;
    let tree_open = pane.file_tree.open;
    let open_menu_visible = pane.file_open_menu;

    let has_diff = file_preview_has_changes(&pane.state.read(cx).repositories.roots, res);
    let diff_res = res.clone();
    let diff_st = pane.state.clone();
    let ent_diff = cx.entity();
    let path_copy = res.relative_path.clone();
    let copy_st = pane.state.clone();
    let ent_toggle_src = cx.entity();
    let ent_toggle_wrap = cx.entity();
    let ent_open_menu = cx.entity();
    let ent_tree = cx.entity();
    let copy_md_text = match pane.file_cache.as_ref().map(|(_, r)| r) {
        Some(Ok(FilePeekContent::Text { raw, .. })) if is_md && !viewing_source => {
            Some(raw.clone())
        }
        _ => None,
    };
    let copy_md_st = pane.state.clone();
    let show_wrap = (!is_image && (!is_md || viewing_source)) || (is_svg && viewing_source);

    let header = h_flex()
        .min_h(px(40.0))
        .py(px(4.0))
        .flex_wrap()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_x(px(6.0))
        .gap_y(px(4.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .min_w(px(140.0))
                .flex_1()
                .overflow_hidden()
                .items_center()
                .child(
                    h_flex()
                        .max_w_full()
                        .overflow_hidden()
                        .h(px(26.0))
                        .px(px(10.0))
                        .gap(px(6.0))
                        .rounded(px(999.0))
                        .bg(p.subcard)
                        .border_1()
                        .border_color(p.hairline)
                        .items_center()
                        .child(render_file_icon(&res.relative_path, 13.0, p))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(p.text_primary)
                                .child(breadcrumb),
                        ),
                ),
        )
        .child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .when(has_diff, |bar| {
                    bar.child(
                        Button::new("rp-file-show-changes")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Replace)
                            .label("Show changes")
                            .tooltip("Show diff in right pane")
                            .on_click(move |_, _, cx| {
                                ent_diff.update(cx, |this, _| this.file_open_menu = false);
                                let r = diff_res.clone();
                                diff_st.update(cx, |s, cx| s.open_diff_in_right_pane(r, cx));
                            }),
                    )
                })
                .when(renderable, |bar| {
                    bar.child(
                        Button::new("rp-file-toggle-source")
                            .ghost()
                            .xsmall()
                            .label(if viewing_source {
                                "Preview"
                            } else {
                                "View source"
                            })
                            .tooltip(if viewing_source {
                                "Show rendered preview"
                            } else {
                                "Show raw source"
                            })
                            .on_click(move |_, _, cx| {
                                ent_toggle_src.update(cx, |this, cx| {
                                    this.file_open_menu = false;
                                    this.file_view_source = !this.file_view_source;
                                    this.state.update(cx, |s, _| s.right_pane_file_line = None);
                                    cx.notify();
                                });
                            }),
                    )
                })
                .when_some(copy_md_text, |bar, raw| {
                    bar.child(
                        Button::new("rp-file-copy-md")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("Copy Markdown")
                            .tooltip_show_delay(std::time::Duration::from_millis(180))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string((*raw).clone()));
                                copy_md_st.update(cx, |s, cx| {
                                    s.push_toast("Copied Markdown.", false);
                                    cx.notify();
                                });
                            }),
                    )
                })
                .when(show_wrap, |bar| {
                    bar.child(
                        Button::new("rp-file-wrap-toggle")
                            .ghost()
                            .xsmall()
                            .compact()
                            .label(if wrapped { "No wrap" } else { "Wrap" })
                            .tooltip("Toggle line wrapping")
                            .when(wrapped, |b| b.text_color(p.accent))
                            .on_click(move |_, _, cx| {
                                ent_toggle_wrap.update(cx, |this, cx| {
                                    this.file_word_wrap = !this.file_word_wrap;
                                    cx.notify();
                                });
                            }),
                    )
                })
                .child(
                    Button::new("rp-file-copy-path")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::FileText)
                        .tooltip("Copy relative path")
                        .tooltip_show_delay(std::time::Duration::from_millis(180))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path_copy.clone()));
                            copy_st.update(cx, |s, cx| {
                                s.push_toast("Copied relative file path.", false);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("rp-file-open-menu-btn")
                        .ghost()
                        .xsmall()
                        .label("Open ▾")
                        .tooltip("Open in Editor or externally")
                        .when(open_menu_visible, |b| b.bg(p.row_selected))
                        .on_click(move |_, win, cx| {
                            ent_open_menu.update(cx, |this, cx| {
                                this.file_open_menu =
                                    crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                                        "rp-file-open-menu",
                                        this.file_open_menu,
                                        win,
                                        cx,
                                    );
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("rp-file-tree-toggle")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::FolderOpen)
                        .tooltip(if tree_open {
                            "Hide workspace tree"
                        } else {
                            "Show workspace tree"
                        })
                        .tooltip_show_delay(std::time::Duration::from_millis(180))
                        .when(tree_open, |b| b.text_color(p.accent))
                        .on_click(move |_, _, cx| {
                            ent_tree.update(cx, |this, cx| {
                                this.file_open_menu = false;
                                this.file_tree.open = !this.file_tree.open;
                                cx.notify();
                            });
                        }),
                ),
        );

    let body: AnyElement = match pane.file_cache.as_ref().map(|(_, r)| r) {
        Some(Ok(FilePeekContent::Image {
            peek,
            svg_lines,
            svg_max_chars,
        })) => {
            if is_svg && viewing_source {
                if let Some(lines) = svg_lines {
                    render_highlighted_source(
                        lines.clone(),
                        *svg_max_chars,
                        wrapped,
                        target_line,
                        &pane.file_peek_scroll,
                        p,
                    )
                } else {
                    render_image_peek(peek, p)
                }
            } else {
                render_image_peek(peek, p)
            }
        }
        Some(Ok(FilePeekContent::Text {
            raw,
            lines,
            max_chars,
        })) => {
            if is_md && !viewing_source {
                render_markdown_preview(res, raw, pane, p)
            } else {
                render_highlighted_source(
                    lines.clone(),
                    *max_chars,
                    wrapped,
                    target_line,
                    &pane.file_peek_scroll,
                    p,
                )
            }
        }
        Some(Ok(FilePeekContent::Unpreviewable { reason, byte_len })) => {
            render_unpreviewable_card(res, reason, *byte_len, pane, p)
        }
        Some(Err(err)) => notice_row(&format!("Unable to read file: {err}"), p),
        None => notice_row(
            if is_image {
                "Loading image preview..."
            } else {
                "Loading file preview..."
            },
            p,
        ),
    };

    let open_menu = open_menu_visible.then(|| render_open_menu(pane, res, p, cx));

    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .child(header)
        .child(body)
        .when_some(open_menu, |d, menu| d.child(menu))
        .into_any_element()
}

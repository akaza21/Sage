//! Slim `22px` Editor status bar and empty-editor placeholder card.

use gpui::{AnyElement, Context, Entity, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::{ActiveOverlay, WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

use super::EditorView;

pub(super) fn render_status_bar(
    state: &Entity<WorkbenchState>,
    language: Option<&'static str>,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let (branch, dirty_count, overflowed, line_col) = {
        let st = state.read(cx);
        let branch = st
            .repositories
            .roots
            .first()
            .and_then(|r| r.branch.clone())
            .unwrap_or_else(|| "no repo".into());
        let dirty: usize = st.repositories.roots.iter().map(|r| r.changes.len()).sum();
        let overflowed = st.repositories.truncated
            || st
                .repositories
                .roots
                .iter()
                .any(|r| r.truncated || r.changes_overflowed);
        (branch, dirty, overflowed, st.active_file_line_col)
    };
    let (git_label, git_color) = match (dirty_count, overflowed) {
        (0, _) => ("Clean".to_owned(), palette.success),
        (n, true) => (format!("{n}+ dirty"), palette.warning),
        (n, false) => (format!("{n} dirty"), palette.warning),
    };

    h_flex()
        .h(px(22.0))
        .w_full()
        .px_3()
        .flex_shrink_0()
        .justify_between()
        .gap_3()
        .bg(palette.subcard)
        .border_t_1()
        .border_color(palette.hairline)
        .text_size(px(11.0))
        .text_color(palette.text_muted)
        .child(
            h_flex()
                .gap_2()
                .child(div().text_color(palette.text_secondary).child(branch))
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().size(px(6.0)).rounded_full().bg(git_color))
                        .child(div().text_color(git_color).child(git_label)),
                ),
        )
        .child(
            h_flex()
                .gap_3()
                .child(div().child(format!("Ln {}, Col {}", line_col.0, line_col.1)))
                .when_some(language, |d, lang| {
                    d.child(div().text_color(palette.text_secondary).child(lang))
                })
                .child(
                    Button::new("editor-status-bar-hide")
                        .xsmall()
                        .ghost()
                        .compact()
                        .icon(IconName::Close)
                        .tooltip("Hide status bar")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |st, cx| {
                                st.show_editor_status_bar = false;
                                cx.notify();
                            });
                        })),
                ),
        )
        .into_any_element()
}

pub(super) fn render_empty_state(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let (has_proj, changed_files) = {
        let st = state.read(cx);
        let has_proj = st.active_project.is_some() && !st.is_active_project_private();
        let files: Vec<_> = if has_proj {
            st.repositories
                .roots
                .iter()
                .flat_map(|r| r.changes.iter())
                .take(5)
                .map(|c| (c.resource.clone(), c.resource.relative_path.clone()))
                .collect()
        } else {
            Vec::new()
        };
        (has_proj, files)
    };
    let open_st = state.clone();
    let (heading, subtitle) = if has_proj {
        (
            "No open files",
            "Open a file from Explorer, Quick Open, or modified files below.",
        )
    } else {
        (
            "No folder open",
            "Open a project folder to browse and edit files.",
        )
    };

    let mut card = v_flex()
        .items_center()
        .gap_3()
        .p_6()
        .min_w(px(320.0))
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(
            Icon::new(IconName::FileText)
                .size(px(26.0))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.text_primary)
                .child(heading),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child(subtitle),
        )
        .child(
            h_flex()
                .gap_2()
                .when(has_proj, |row| {
                    row.child(
                        Button::new("editor-empty-quick-open")
                            .small()
                            .secondary()
                            .icon(IconName::Search)
                            .label("Quick Open (Ctrl+P)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |st, cx| {
                                    st.overlay = Some(ActiveOverlay::QuickOpen);
                                    cx.notify();
                                });
                            })),
                    )
                })
                .child(
                    Button::new("editor-empty-open-folder")
                        .small()
                        .secondary()
                        .icon(Icon::new(AssetIcon::FolderPlus))
                        .label("Open Folder…")
                        .on_click(move |_, _, cx| prompt_open_project_folder(open_st.clone(), cx)),
                ),
        );

    if !changed_files.is_empty() {
        let hover = palette.row_hover;
        let mut list = v_flex().w_full().pt_2().gap_1().child(
            div()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child("Modified files"),
        );
        for (idx, (res, path)) in changed_files.into_iter().enumerate() {
            let st = state.clone();
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("editor-empty-chg-{idx}")))
                    .h(px(26.0))
                    .px_2()
                    .gap_2()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .on_click(move |_, _, cx| {
                        let r = res.clone();
                        st.update(cx, |s, cx| s.open_file_tab(r, cx));
                    })
                    .child(
                        Icon::new(IconName::FileText)
                            .size(px(12.0))
                            .text_color(palette.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(path),
                    ),
            );
        }
        card = card.child(list);
    }

    div()
        .flex_1()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(palette.card)
        .child(card)
        .into_any_element()
}

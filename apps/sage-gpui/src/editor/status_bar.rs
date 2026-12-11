//! Slim `22px` Editor status bar and empty-editor placeholder card.

use gpui::{AnyElement, Context, Entity, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::state::{ActiveOverlay, WorkbenchState};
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

    let (git_badge_label, git_badge_color) = if dirty_count == 0 {
        ("Clean".to_owned(), palette.success)
    } else if overflowed {
        (format!("{dirty_count}+ dirty"), palette.warning)
    } else {
        (format!("{dirty_count} dirty"), palette.warning)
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
                        .child(div().size(px(6.0)).rounded_full().bg(git_badge_color))
                        .child(div().text_color(git_badge_color).child(git_badge_label)),
                ),
        )
        .child(
            h_flex()
                .gap_3()
                .child(div().child(format!("Ln {}, Col {}", line_col.0, line_col.1)))
                .when_some(language, |this, lang| {
                    this.child(div().text_color(palette.text_secondary).child(lang))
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

pub(super) fn render_empty_state(palette: SagePalette, cx: &mut Context<EditorView>) -> AnyElement {
    div()
        .flex_1()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(palette.card)
        .child(
            v_flex()
                .items_center()
                .gap_2()
                .p_6()
                .rounded(px(10.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .child(
                    Icon::new(IconName::FileText)
                        .large()
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.text_primary)
                        .child("No open files"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("Select a file from Explorer, Search, or Source Control."),
                )
                .child(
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
                ),
        )
        .into_any_element()
}

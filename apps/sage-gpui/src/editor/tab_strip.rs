//! Single `File | Diff | Settings` tab strip and dirty-tab close guard banner.

use gpui::{AnyElement, App, Context, Entity, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_domain::resource::ResourceRef;

use crate::state::{EditorTab, EditorTabKind, WorkbenchState};
use crate::theme::SagePalette;

use super::EditorView;

/// Opens a File or Diff tab bound permanently to `project_id` (even if `active_project` changed).
pub(super) fn open_tab_for_project(
    state: &Entity<WorkbenchState>,
    project_id: String,
    resource: ResourceRef,
    is_diff: bool,
    cx: &mut App,
) {
    state.update(cx, |st, cx| {
        if is_diff {
            st.open_diff_tab_for_project(project_id, resource, cx);
        } else {
            st.open_file_tab_for_project(project_id, resource, cx);
        }
    });
}

pub(super) fn render_tab_strip(
    tabs: &[EditorTab],
    active_id: Option<&str>,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let tab_items = tabs.iter().enumerate().map(|(idx, tab)| {
        let is_active = active_id == Some(tab.id.as_str());
        let (icon, is_dirty) = match &tab.kind {
            EditorTabKind::File { dirty, .. } => (IconName::FileText, *dirty),
            EditorTabKind::Diff { .. } => (IconName::Replace, false),
            EditorTabKind::Settings => (IconName::Settings, false),
        };
        let id_select = tab.id.clone();
        let id_close = tab.id.clone();

        h_flex()
            .h(px(28.0))
            .px_2()
            .gap_1()
            .flex_shrink_0()
            .rounded(px(7.0))
            .when(is_active, |this| this.bg(palette.row_selected))
            .when(!is_active, |this| {
                this.hover(move |s| s.bg(palette.row_hover))
            })
            .child(
                h_flex()
                    .id(("editor-tab", idx))
                    .h_full()
                    .gap_1p5()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_tab(id_select.clone(), cx);
                    }))
                    .child(Icon::new(icon).xsmall().text_color(if is_active {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    }))
                    .child(
                        div()
                            .max_w(px(180.0))
                            .text_xs()
                            .text_color(if is_active {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            })
                            .truncate()
                            .child(tab.title.clone()),
                    )
                    .when(is_dirty, |this| {
                        this.child(div().size(px(6.0)).rounded_full().bg(palette.warning))
                    }),
            )
            .child(
                Button::new(("editor-tab-close", idx))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Close)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_close_tab(id_close.clone(), cx);
                    })),
            )
    });

    h_flex()
        .h(px(40.0))
        .w_full()
        .px(px(6.0))
        .gap(px(4.0))
        .items_center()
        .flex_shrink_0()
        .bg(palette.card)
        .border_b_1()
        .border_color(palette.hairline)
        .children(tab_items)
        .overflow_x_scrollbar()
        .id("editor-tab-strip")
        .into_any_element()
}

pub(super) fn render_close_confirm_banner(
    tab_id: String,
    tab_title: String,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let id_save = tab_id.clone();
    let id_discard = tab_id;

    h_flex()
        .h(px(34.0))
        .w_full()
        .px_3()
        .flex_shrink_0()
        .justify_between()
        .gap_2()
        .bg(palette.subcard)
        .border_b_1()
        .border_color(palette.warning)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .text_color(palette.warning),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_primary)
                        .truncate()
                        .child(format!("Save changes to {tab_title} before closing?")),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(
                    Button::new("editor-close-confirm-save")
                        .xsmall()
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_save_and_close(&id_save, cx);
                        })),
                )
                .child(
                    Button::new("editor-close-confirm-discard")
                        .xsmall()
                        .danger()
                        .label("Discard")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_discard_and_close(&id_discard, cx);
                        })),
                )
                .child(
                    Button::new("editor-close-confirm-cancel")
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_close_tab = None;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

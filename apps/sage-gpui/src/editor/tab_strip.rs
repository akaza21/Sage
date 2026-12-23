//! Single `File | Diff | Settings` tab strip and dirty-tab close guard banner.

use gpui::{
    AnyElement, App, Context, Entity, MouseButton, MouseDownEvent, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_domain::resource::ResourceRef;

use crate::back_button::BackButton;
use crate::file_actions::{FileContextMenuTarget, render_file_context_menu};
use crate::file_icons::render_file_icon;
use crate::state::{EditorOriginChat, EditorTab, EditorTabKind, WorkbenchState};
use crate::theme::SagePalette;

use super::EditorView;
use crate::ui::ghost_icon_button;

const EDITOR_TAB_CTX_MENU_ID: &str = "editor-file-tab-ctx";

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
    hovered_id: Option<&str>,
    origin: Option<&EditorOriginChat>,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    window: &Window,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let tab_items = tabs.iter().enumerate().map(|(idx, tab)| {
        let is_active = active_id == Some(tab.id.as_str());
        let is_hovered = hovered_id == Some(tab.id.as_str());
        let (icon_el, is_dirty): (AnyElement, bool) = match &tab.kind {
            EditorTabKind::File {
                resource, dirty, ..
            } => (
                render_file_icon(&resource.relative_path, 13.0, &palette),
                *dirty,
            ),
            EditorTabKind::Diff { .. } => (
                Icon::new(IconName::Replace)
                    .size(px(13.0))
                    .text_color(if is_active {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    })
                    .into_any_element(),
                false,
            ),
            EditorTabKind::Settings => (
                Icon::new(IconName::Settings)
                    .size(px(13.0))
                    .text_color(if is_active {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    })
                    .into_any_element(),
                false,
            ),
        };
        let id_hover = tab.id.clone();
        let id_select = tab.id.clone();
        let id_close = tab.id.clone();
        let file_ctx = match &tab.kind {
            EditorTabKind::File {
                project_id,
                resource,
                ..
            } => Some((project_id.clone(), resource.clone())),
            _ => None,
        };
        let show_dot = is_dirty && !is_hovered;
        let show_close = is_hovered || (is_active && !is_dirty);

        h_flex()
            .id(("editor-tab-shell", idx))
            .debug_selector(move || format!("editor-tab-shell-{idx}"))
            .relative()
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(palette.hairline)
            .when(is_active, |this| this.bg(palette.card))
            .when(!is_active, |this| {
                this.bg(palette.window)
                    .hover(move |s| s.bg(palette.row_hover))
            })
            .when_some(file_ctx, |this, (project_id, resource)| {
                this.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        view.tab_context_menu = Some(FileContextMenuTarget {
                            project_id: project_id.clone(),
                            resource: resource.clone(),
                            is_dir: false,
                            position: ev.position,
                        });
                        cx.notify();
                    }),
                )
            })
            .on_hover(cx.listener(move |this, &entered, _, cx| {
                if entered {
                    if this.hovered_tab.as_deref() != Some(id_hover.as_str()) {
                        this.hovered_tab = Some(id_hover.clone());
                        cx.notify();
                    }
                } else if this.hovered_tab.as_deref() == Some(id_hover.as_str()) {
                    this.hovered_tab = None;
                    cx.notify();
                }
            }))
            .when(is_active, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(palette.accent),
                )
            })
            .child(
                h_flex()
                    .id(("editor-tab", idx))
                    .h_full()
                    .pl(px(11.0))
                    .pr(px(6.0))
                    .gap(px(6.0))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_tab(id_select.clone(), cx);
                    }))
                    .child(icon_el)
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
                    ),
            )
            .child(
                div()
                    .w(px(24.0))
                    .h_full()
                    .pr(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .when(show_dot, |slot| {
                        slot.child(div().size(px(8.0)).rounded_full().bg(palette.warning))
                    })
                    .when(show_close, |slot| {
                        slot.child(
                            ghost_icon_button(
                                ("editor-tab-close", idx),
                                IconName::Close,
                                "Close tab",
                            )
                            .size(px(20.0))
                            .rounded(px(4.0))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.request_close_tab(id_close.clone(), cx);
                                },
                            )),
                        )
                    }),
            )
    });

    let back_control = origin.map(|orig| {
        let st_back = state.clone();
        let label = orig.chat_title.clone();
        let tip = crate::platform::back_to_chat_tooltip(
            &orig.chat_title,
            crate::platform::TargetPlatform::CURRENT,
        );
        h_flex()
            .flex_shrink_0()
            .h_full()
            .pl(px(8.0))
            .pr(px(8.0))
            .items_center()
            .border_r_1()
            .border_color(palette.hairline)
            .child(
                BackButton::new("editor-back-to-chat", label, palette)
                    .max_w_px(180.0)
                    .tooltip(tip)
                    .on_click(move |_, _, cx| {
                        st_back.update(cx, |s, cx| {
                            s.return_to_origin_chat_from_editor(cx);
                        });
                    }),
            )
    });

    let unsaved_elsewhere = state.read(cx).unsaved_files_in_other_folders();
    let unsaved_control = unsaved_elsewhere
        .text(window.viewport_size().width < px(860.0))
        .map(|text| {
            let state = state.clone();
            h_flex().flex_shrink_0().pl(px(8.0)).pr(px(8.0)).child(
                Button::new("editor-unsaved-elsewhere")
                    .debug_selector(|| "editor-unsaved-elsewhere".into())
                    .ghost()
                    .xsmall()
                    .max_w(px(220.0))
                    .text_color(palette.warning)
                    .label(text)
                    .tooltip(format!(
                        "Go to the unsaved files in {}",
                        unsaved_elsewhere.folders.join(", ")
                    ))
                    .on_click(move |_, _, cx| {
                        state.update(cx, |s, cx| s.show_unsaved_file_in_other_folder(cx));
                    }),
            )
        });

    h_flex()
        .h(px(44.0))
        .w_full()
        .items_center()
        .flex_shrink_0()
        .bg(palette.window)
        .border_b_1()
        .border_color(palette.hairline)
        .when_some(back_control, |bar, back| bar.child(back))
        .child(
            h_flex()
                .id("editor-tab-strip")
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .children(tab_items)
                .overflow_x_scrollbar(),
        )
        .children(unsaved_control)
        .into_any_element()
}

pub(super) fn render_tab_context_menu(
    view: &EditorView,
    window: &Window,
    cx: &mut Context<EditorView>,
) -> Option<AnyElement> {
    let target = view.tab_context_menu.clone()?;
    let ent = cx.entity();
    Some(render_file_context_menu(
        EDITOR_TAB_CTX_MENU_ID,
        target,
        &view.root_bounds,
        view.state.clone(),
        window,
        move |cx| {
            ent.update(cx, |this, cx| {
                if this.tab_context_menu.take().is_some() {
                    cx.notify();
                }
            });
        },
        cx,
    ))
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
                        .debug_selector(|| "editor-close-discard".to_owned())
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

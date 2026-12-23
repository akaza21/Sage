//! Row renderers for the Explorer rail panel.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent,
    SharedString, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::resource::ResourceRef;

use crate::file_actions::FileContextMenuTarget;
use crate::file_icons::render_file_icon;
use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

use super::dir_tree::TreeRow;
use super::rail::{EditorRail, EditorRailEvent, project_and_runtime};
use super::tab_drag::{DraggedTitle, EditorDrag};
use crate::ui::Labeled as _;
use crate::ui::ghost_icon_button;

pub(super) fn notice_text(text: String, color: Hsla) -> AnyElement {
    div()
        .p_3()
        .text_xs()
        .text_color(color)
        .child(text)
        .into_any_element()
}

pub(super) fn section_header(
    title: &str,
    btn_id: &'static str,
    tip: &'static str,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .h(px(44.0))
        .px_3()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_muted)
                .truncate()
                .child(title.to_owned()),
        )
        .child(
            h_flex()
                .id(btn_id)
                .size(px(26.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .labeled(tip)
                .child(
                    Icon::new(AssetIcon::RefreshCw)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .on_click(on_click),
        )
        .into_any_element()
}

pub(super) fn render_no_folder_empty_state(
    state: Entity<WorkbenchState>,
    palette: SagePalette,
) -> AnyElement {
    v_flex()
        .p_3()
        .gap_2p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_secondary)
                .child("No Folder Opened"),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child("You have not yet opened a folder."),
        )
        .child(
            h_flex()
                .id("rail-explorer-open-folder")
                .h(px(28.0))
                .w_full()
                .px_3()
                .gap_1p5()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .bg(palette.accent)
                .text_color(palette.text_inverse)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(move |s| s.opacity(0.9))
                .on_click(move |_, _, cx| {
                    prompt_open_project_folder(state.clone(), cx);
                })
                .child(
                    Icon::new(AssetIcon::FolderPlus)
                        .size(px(13.0))
                        .text_color(palette.text_inverse),
                )
                .child("Open Folder"),
        )
        .into_any_element()
}

pub(super) fn render_tree_row(
    idx: usize,
    row: TreeRow,
    active_res: Option<&ResourceRef>,
    selected_res: Option<&ResourceRef>,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let is_dir = row.entry.kind == "directory";
    let is_active = !is_dir && active_res == Some(&row.entry.resource);
    let is_selected = selected_res == Some(&row.entry.resource);
    let dir_icon = if row.expanded {
        IconName::FolderOpen
    } else {
        IconName::Folder
    };
    let resource = row.entry.resource.clone();
    let res_ren = row.entry.resource.clone();
    let res_trash = row.entry.resource.clone();
    let for_menu = row.entry.resource.clone();
    let dragged = row.entry.resource.clone();
    let title = SharedString::from(row.entry.name.clone());
    let name_for_ren = row.entry.name.clone();
    let color = if row.entry.ignored {
        palette.text_dim
    } else if is_active || is_selected {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let chevron = if row.expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let leading_icon: AnyElement = if is_dir {
        Icon::new(dir_icon)
            .xsmall()
            .text_color(palette.accent_text)
            .into_any_element()
    } else {
        render_file_icon(&row.entry.resource.relative_path, 13.0, &palette)
    };
    let rel_for_dbg = row.entry.resource.relative_path.clone();
    h_flex()
        .id(("explorer-row", idx))
        .debug_selector(move || format!("explorer-entry-{rel_for_dbg}"))
        .h(px(26.0))
        .mx(px(4.0))
        .pl(px(6.0 + (row.depth as f32) * 14.0))
        .pr_1()
        .gap_1()
        .rounded(px(6.0))
        .cursor_pointer()
        .when(is_active || is_selected, |this| {
            this.bg(palette.row_selected)
        })
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.explorer.focus, cx);
            this.explorer.selected_resource = Some(resource.clone());
            if is_dir {
                this.explorer.toggle_dir(
                    &this.state,
                    resource.root_id.clone(),
                    resource.relative_path.clone(),
                    cx,
                );
            } else {
                let r = resource.clone();
                this.state.update(cx, |st, cx| st.open_file_tab(r, cx));
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let Some((project_id, _)) = project_and_runtime(&this.state, cx) else {
                    return;
                };
                this.explorer.selected_resource = Some(for_menu.clone());
                cx.emit(EditorRailEvent::OpenFileMenu(FileContextMenuTarget {
                    project_id,
                    resource: for_menu.clone(),
                    is_dir,
                    in_tree: true,
                    position: event.position,
                }));
                cx.notify();
            }),
        )
        .when(!is_dir, |this| {
            this.on_drag(EditorDrag::File(dragged), move |_, _, _, cx| {
                cx.new(|cx| DraggedTitle::new(title.clone(), palette, cx))
            })
        })
        .when(is_dir, |this| {
            this.child(Icon::new(chevron).xsmall().text_color(palette.text_muted))
        })
        .child(leading_icon)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(color)
                .truncate()
                .child(row.entry.name),
        )
        .when(is_selected && !is_dir, |this| {
            this.child(
                ghost_icon_button(("exp-ren", idx), IconName::Settings2, "Rename file").on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.explorer
                            .start_rename(res_ren.clone(), name_for_ren.clone(), cx);
                    }),
                ),
            )
        })
        .when(is_selected, |this| {
            this.child(
                ghost_icon_button(("exp-trash", idx), IconName::Delete, "Move to Trash").on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.explorer.request_trash(res_trash.clone(), is_dir, cx);
                    }),
                ),
            )
        })
        .into_any_element()
}

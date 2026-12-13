//! Row renderers for the Explorer rail panel.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Hsla, MouseButton, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;

use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

use super::rail::EditorRail;

pub(super) struct TreeRow {
    pub(super) entry: WorkspaceEntry,
    pub(super) depth: usize,
    pub(super) expanded: bool,
}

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
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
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
    let icon = match (is_dir, row.expanded) {
        (true, true) => IconName::FolderOpen,
        (true, false) => IconName::Folder,
        (false, _) => IconName::FileText,
    };
    let resource = row.entry.resource.clone();
    let res_ren = row.entry.resource.clone();
    let res_trash = row.entry.resource.clone();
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
    let icon_color = if is_dir {
        palette.accent_text
    } else {
        palette.text_muted
    };
    h_flex()
        .id(("explorer-row", idx))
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
        .on_click(cx.listener(move |this, _, _, cx| {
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
        .when(is_dir, |this| {
            this.child(Icon::new(chevron).xsmall().text_color(palette.text_muted))
        })
        .child(Icon::new(icon).xsmall().text_color(icon_color))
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
                Button::new(("exp-ren", idx))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Settings2)
                    .tooltip("Rename file")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.explorer
                            .start_rename(res_ren.clone(), name_for_ren.clone(), cx);
                    })),
            )
        })
        .when(is_selected, |this| {
            this.child(
                Button::new(("exp-trash", idx))
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(IconName::Delete)
                    .tooltip("Move to Trash")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.explorer.request_trash(res_trash.clone(), is_dir, cx);
                    })),
            )
        })
        .into_any_element()
}

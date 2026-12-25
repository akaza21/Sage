//! Row renderers for the Explorer rail panel.

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent, Role,
    SharedString, Stateful, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::resource::ResourceRef;
use sage_workspace::resource_trash::TRASH_NAME;

use crate::file_icons::render_file_icon;
use crate::shell::{CloneRepository, ShowWelcome};
use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;
use crate::ui::fold_icon;

use super::dir_tree::TreeRow;
use super::rail::{EditorRail, EditorRailEvent};
use super::rail_explorer::{CHANGE_INSIDE, ExplorerState};
use super::rail_explorer_move::folder_of;
use super::rail_git_rows::INDENT_PER_FOLDER;
use super::tab_drag::{DraggedTitle, EditorDrag};
use crate::file_actions::{FileMenu, MenuTarget};
use crate::ui::{outlined_button, panel_icon_button};

pub(super) fn notice_text(text: String, color: Hsla) -> AnyElement {
    div()
        .p_3()
        .text_xs()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// `35px` title row at the top of every side bar view. Callers add the view's buttons.
pub(super) fn side_bar_title(title: impl Into<SharedString>) -> Div {
    h_flex()
        .h(px(35.0))
        .flex_shrink_0()
        .pl(px(14.0))
        .pr(px(8.0))
        .gap(px(4.0))
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
}

/// `28px` header that opens and closes one section of a side bar view.
pub(super) fn pane_header(
    id: &'static str,
    title: impl Into<SharedString>,
    open: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let title = title.into();
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(title.clone())
        .aria_expanded(open)
        .h(px(28.0))
        .flex_shrink_0()
        .mx(px(4.0))
        .px(px(3.0))
        .gap(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .focus_visible(move |header| header.border_color(palette.accent))
        .cursor_pointer()
        .hover(move |header| header.bg(palette.row_hover))
        .child(
            fold_icon(open)
                .size(px(14.0))
                .text_color(palette.text_secondary),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

pub(super) const ROW_HEIGHT: f32 = 22.0;

pub(super) fn side_bar_row(id: String, is_selected: bool, p: SagePalette) -> Stateful<Div> {
    let selector = id.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .role(Role::Button)
        .h(px(ROW_HEIGHT))
        .w_full()
        .rounded(px(4.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .focus_visible(move |row| row.border_color(p.accent))
        .cursor_pointer()
        .text_size(px(13.0))
        .map(|row| {
            if is_selected {
                row.bg(p.row_selected)
            } else {
                row.hover(move |row| row.bg(p.row_hover))
            }
        })
}

pub(super) fn row_icon(icon: impl Into<Icon>, p: SagePalette) -> Icon {
    icon.into()
        .size(px(14.0))
        .flex_shrink_0()
        .text_color(p.text_secondary)
}

pub(super) fn count_pill(count: impl Into<SharedString>, p: SagePalette) -> Div {
    div()
        .flex_shrink_0()
        .min_w(px(18.0))
        .h(px(18.0))
        .px(px(5.0))
        .rounded(px(9.0))
        .bg(p.row_selected)
        .text_center()
        .text_size(px(10.0))
        .line_height(px(18.0))
        .child(count.into())
}

pub(super) fn status_letter(letter: &'static str, color: Hsla) -> Div {
    div()
        .w(px(14.0))
        .flex_shrink_0()
        .text_center()
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(letter)
}

pub(super) fn render_no_folder_empty_state(
    state: Entity<WorkbenchState>,
    has_recent: bool,
    palette: SagePalette,
) -> AnyElement {
    let choice = |id, label| {
        outlined_button(id, label, &palette)
            .w_full()
            .h(px(26.0))
            .justify_center()
            .rounded(px(4.0))
    };
    v_flex()
        .py(px(4.0))
        .px(px(14.0))
        .gap(px(8.0))
        .text_size(px(13.0))
        .child("You have not yet opened a folder.")
        .child(
            h_flex()
                .id("rail-explorer-open-folder")
                .role(Role::Button)
                .aria_label("Open Folder")
                .tab_index(0)
                .h(px(26.0))
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(palette.text_primary)
                .focus_visible(move |button| button.border_color(palette.accent))
                .bg(palette.text_primary)
                .text_color(palette.card)
                .cursor_pointer()
                .hover(|button| button.opacity(0.92))
                .on_click(move |_, _, cx| prompt_open_project_folder(state.clone(), cx))
                .child("Open Folder"),
        )
        .when(has_recent, |choices| {
            choices.child(choice("rail-explorer-open-recent", "Open Recent").on_click(
                |_, window, cx| {
                    window.dispatch_action(Box::new(ShowWelcome), cx);
                },
            ))
        })
        .child(div().mt(px(6.0)).child("Or start from a repository."))
        .child(
            choice("rail-explorer-clone", "Clone Repository").on_click(|_, window, cx| {
                window.dispatch_action(Box::new(CloneRepository), cx);
            }),
        )
        .into_any_element()
}

impl ExplorerState {
    pub(super) fn render_tree_row(
        &self,
        row: &TreeRow,
        is_active: bool,
        has_focus: bool,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        let is_dir = row.entry.kind == "directory";
        let resource = &row.entry.resource;
        let is_active = !is_dir && is_active;
        let is_selected = self.selected_resource.as_ref() == Some(resource);
        let is_cut = self
            .held_file
            .as_ref()
            .is_some_and(|held| !held.is_copy && held.file == *resource);
        let folder = if is_dir {
            resource.clone()
        } else {
            folder_of(resource)
        };
        let is_landing =
            cx.has_active_drag() && self.is_landing_on(&folder) && !folder.relative_path.is_empty();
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
        let change = self.change_of(&row.entry.resource);
        let change_color = change.map(|(_, tone)| tone.color(&palette));
        let color = if row.entry.ignored || is_cut {
            palette.text_dim
        } else if let Some(color) = change_color {
            color
        } else {
            palette.text_primary
        };
        let leading_icon: AnyElement = if is_dir {
            Icon::new(dir_icon)
                .size(px(14.0))
                .text_color(palette.text_secondary)
                .into_any_element()
        } else {
            render_file_icon(&row.entry.resource.relative_path, 14.0, &palette)
        };
        let rel_for_dbg = row.entry.resource.relative_path.clone();
        let id = |part| {
            let ResourceRef {
                root_id,
                relative_path,
            } = &row.entry.resource;
            SharedString::from(format!("explorer-{part}-{root_id}:{relative_path}"))
        };
        h_flex()
            .id(id("row"))
            .debug_selector(move || format!("explorer-entry-{rel_for_dbg}"))
            .role(Role::TreeItem)
            .aria_label(match change {
                Some((badge, _)) if badge != CHANGE_INSIDE => {
                    format!("{}, {badge}", row.entry.name)
                }
                _ => row.entry.name.clone(),
            })
            .aria_level(row.depth + 1)
            .aria_selected(is_selected)
            .when(is_dir, |this| this.aria_expanded(row.expanded))
            .when(is_selected, |this| this.aria_active_descendant())
            .relative()
            .h(px(22.0))
            .flex_shrink_0()
            .border_1()
            .border_color(if is_selected && has_focus {
                palette.accent
            } else {
                gpui::transparent_black()
            })
            .pl(px(6.0 + row.depth as f32 * INDENT_PER_FOLDER))
            .pr_1()
            .gap(px(5.0))
            .rounded(px(4.0))
            .text_size(px(13.0))
            .cursor_pointer()
            .when(is_active || is_selected, |this| {
                this.bg(palette.row_selected)
            })
            .hover(move |s| s.bg(palette.row_hover))
            .when(is_landing, |this| this.bg(palette.accent.opacity(0.16)))
            .on_drag_move(cx.listener(move |this, event, _, cx| {
                this.explorer.drag_over_row(&folder, event, cx);
            }))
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
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.explorer.focus, cx);
                    this.explorer.selected_resource = Some(for_menu.clone());
                    cx.emit(EditorRailEvent::OpenFileMenu(FileMenu {
                        target: MenuTarget::TreeEntry {
                            resource: for_menu.clone(),
                            is_dir,
                        },
                        position: event.position,
                    }));
                    cx.notify();
                }),
            )
            .when(!is_dir, |this| {
                this.on_drag(EditorDrag::File(dragged), move |_, grabbed_at, _, cx| {
                    cx.new(|cx| DraggedTitle::new(title.clone(), grabbed_at, palette, cx))
                })
            })
            .children((0..row.depth).map(|level| {
                div()
                    .absolute()
                    .top(px(-1.0))
                    .bottom(px(-1.0))
                    .left(px(13.0 + level as f32 * INDENT_PER_FOLDER))
                    .w(px(1.0))
                    .bg(palette.hairline)
            }))
            .child(div().size(px(16.0)).flex_shrink_0().when(is_dir, |slot| {
                slot.child(
                    fold_icon(row.expanded)
                        .size(px(16.0))
                        .text_color(palette.text_secondary),
                )
            }))
            .child(leading_icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(color)
                    .truncate()
                    .child(row.entry.name.clone()),
            )
            .when_some(change, |this, (badge, tone)| {
                let color = tone.color(&palette);
                let mark = div().flex_shrink_0().mx(px(6.0));
                this.child(if badge == CHANGE_INSIDE {
                    mark.size(px(6.0)).rounded_full().bg(color)
                } else {
                    mark.text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(badge)
                })
            })
            .when(is_selected, |this| {
                this.child(
                    panel_icon_button(id("rename"), IconName::Settings2, "Rename").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.explorer
                                .start_rename(res_ren.clone(), name_for_ren.clone(), cx);
                        }),
                    ),
                )
                .child(
                    panel_icon_button(
                        id("trash"),
                        AssetIcon::Trash,
                        format!("Move to {TRASH_NAME}"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.explorer
                            .request_trash(&this.state, res_trash.clone(), is_dir, cx);
                    })),
                )
            })
            .into_any_element()
    }
}

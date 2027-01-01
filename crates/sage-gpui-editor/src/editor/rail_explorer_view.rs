//! Explorer rail view rendering: header actions, multi-root sections, and file tree.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, Role, div, prelude::*, px,
    uniform_list,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_domain::resource::ResourceRef;

use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::runtime::MAX_EXPLORER_ENTRIES;
use sage_gpui_core::shell_shared::keybindings::DismissOverlay;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;

use super::rail::{EditorRail, EditorRailEvent, active_tab_resource, project_and_runtime};
use super::rail_explorer::{
    CopyFile, CopyFilePath, CutFile, DeleteEntry, ExplorerRow, ExplorerState, OpenToTheSide,
    PasteFile, RenameFile, RevealFile, RowsCacheKey,
};
use super::rail_explorer_move::top_folder;
use super::rail_rows::{
    ROW_HEIGHT, notice_text, pane_header, render_no_folder_empty_state, side_bar_title,
};
use sage_gpui_core::file_actions::{
    FileMenu, MenuTarget, copy_full_path, hand_to_system, reveal_path_in_folder,
};
use sage_gpui_core::ui::{asks_for_menu, panel_icon_button, words};

fn line_of_text(text: String, palette: SagePalette) -> Div {
    words(10.5, palette.text_muted, text)
        .h(px(ROW_HEIGHT))
        .line_height(px(ROW_HEIGHT))
        .px_2p5()
        .truncate()
}

impl EditorRail {
    fn selected_with_project(&self, cx: &Context<Self>) -> Option<(String, ResourceRef)> {
        let (project_id, _) = project_and_runtime(&self.state, cx)?;
        Some((project_id, self.explorer.selected_resource.clone()?))
    }
}

impl ExplorerState {
    pub(super) fn rows(&self, state: &WorkbenchState) -> Arc<Vec<ExplorerRow>> {
        let is_private = state.is_active_project_private();
        let project = state.active_project.as_ref().filter(|_| !is_private);
        let roots = project.map_or(&[][..], |project| &project.roots);
        let key = RowsCacheKey {
            tree_revision: self.tree.revision(),
            project_id: project.map(|p| p.id.clone()),
            root_count: roots.len(),
            is_private,
            selected: self.selected_resource.clone(),
            filter: String::new(),
        };
        if let Some(cached) = self.cached_rows.try_borrow().ok()
            && cached.key == key
        {
            return Arc::clone(&cached.rows);
        }
        let (mut rows, mut hit_cap) = (Vec::new(), false);
        for root in roots {
            if roots.len() > 1 {
                rows.push(ExplorerRow::Folder(root.name.clone()));
            }
            let mut entries = Vec::new();
            self.tree.collect_rows(&root.id, &mut entries, &mut hit_cap);
            rows.extend(entries.into_iter().map(ExplorerRow::Entry));
        }
        rows.extend(hit_cap.then_some(ExplorerRow::Limit));
        let rows = Arc::new(rows);
        if let Ok(mut cached) = self.cached_rows.try_borrow_mut() {
            cached.key = key;
            cached.rows = Arc::clone(&rows);
        }
        rows
    }

    pub(super) fn render(
        &self,
        rail: &EditorRail,
        has_focus: bool,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        let st = rail.state.read(cx);
        let active_res = active_tab_resource(st);
        let has_recent = !st.recent_folders().is_empty();
        let has_user_project = st.active_project.is_some() && !st.is_active_project_private();
        let rows = self.rows(st);
        let is_empty = !rows.iter().any(|row| matches!(row, ExplorerRow::Entry(_)));

        let folder_name = st
            .active_project
            .as_ref()
            .filter(|_| has_user_project)
            .map_or_else(|| "No Folder Opened".to_owned(), |p| p.name.clone());
        let files_header =
            h_flex()
                .pr_1()
                .child(
                    pane_header("rail-pane-files", folder_name, self.files_open, palette)
                        .flex_1()
                        .min_w_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.explorer.files_open = !this.explorer.files_open;
                            cx.notify();
                        })),
                )
                .child(
                    h_flex()
                        .gap_0p5()
                        .when(has_user_project, |bar| {
                            let new_file =
                                panel_icon_button("exp-new-file", AssetIcon::FilePlus, "New File");
                            let new_folder = panel_icon_button(
                                "exp-new-folder",
                                AssetIcon::FolderPlus,
                                "New Folder",
                            );
                            let collapse = panel_icon_button(
                                "exp-collapse-all",
                                AssetIcon::ChevronsDownUp,
                                "Collapse All Folders",
                            );
                            bar.child(new_file.on_click(cx.listener(|this, _, _, cx| {
                                this.explorer.start_new_file(&this.state, cx);
                            })))
                            .child(new_folder.on_click(cx.listener(|this, _, _, cx| {
                                this.explorer.start_new_folder(&this.state, cx);
                            })))
                            .child(collapse.on_click(
                                cx.listener(|this, _, _, cx| this.explorer.collapse_all(cx)),
                            ))
                        })
                        .child(
                            panel_icon_button(
                                "rail-explorer-refresh",
                                AssetIcon::RefreshCw,
                                "Refresh files",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explorer.force_refresh(&this.state, cx);
                            })),
                        ),
                );

        let crud_banner = self.render_crud_banner(palette, cx);
        let body = if let Some(err) = self.tree.error() {
            notice_text(err.to_owned(), palette.danger)
        } else if self.tree.is_loading() && is_empty {
            div()
                .p_3()
                .child(sage_gpui_core::loading::render_list_skeleton(
                    "editor-explorer-skeleton",
                    5,
                    palette,
                    true,
                ))
                .into_any_element()
        } else if !has_user_project {
            render_no_folder_empty_state(rail.state.clone(), has_recent, palette)
        } else if is_empty {
            div()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.explorer.focus, cx);
                        this.explorer.selected_resource = None;
                        cx.notify();
                    }),
                )
                .child(notice_text(
                    "This folder is empty.".into(),
                    palette.text_muted,
                ))
                .into_any_element()
        } else {
            let count = rows.len();
            let draw = cx.processor(move |rail, range: Range<usize>, _, cx| {
                let trash_name = rail.state.read(cx).trash_name();
                let rows = rows.get(range).unwrap_or_default().iter();
                rows.map(|row| match row {
                    ExplorerRow::Folder(name) => line_of_text(name.clone(), palette)
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .into_any_element(),
                    ExplorerRow::Entry(row) => {
                        let is_active = active_res.as_ref() == Some(&row.entry.resource);
                        let row = rail
                            .explorer
                            .render_tree_row(row, is_active, has_focus, palette, trash_name, cx);
                        div()
                            .w_full()
                            .px(px(4.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(row)
                            .into_any_element()
                    }
                    ExplorerRow::Limit => {
                        let limit =
                            format!("Only the first {MAX_EXPLORER_ENTRIES} entries are shown.");
                        line_of_text(limit, palette)
                            .debug_selector(|| "explorer-limit".to_owned())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .into_any_element()
                    }
                })
                .collect()
            });
            let list = uniform_list("rail-explorer-scroll", count, draw)
                .size_full()
                .py_1()
                .track_scroll(&self.scroll)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.explorer.focus, cx);
                        this.explorer.selected_resource = None;
                        cx.notify();
                    }),
                );
            div()
                .relative()
                .size_full()
                .child(list)
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };

        let files_open = self.files_open;
        let project = rail.state.read(cx).active_project.as_ref();
        let first_root = project
            .filter(|_| has_user_project)
            .and_then(|project| project.roots.first())
            .map(|root| top_folder(&root.id));
        let lands_on_top = first_root
            .as_ref()
            .is_some_and(|root| cx.has_active_drag() && self.is_landing_on(root));
        v_flex()
            .id("file-tree")
            .role(Role::Tree)
            .aria_label("Explorer")
            .track_focus(&self.focus)
            .key_context("FileTree")
            .on_action(cx.listener(|this, _: &OpenToTheSide, _, cx| {
                this.explorer.open_selected_beside(&this.state, cx);
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                if PopoverDismissRegistry::dismiss_all(cx) {
                    return;
                }
                let was_held = this.explorer.held_file.take().is_some();
                if this.explorer.crud_mode.is_some() {
                    this.explorer.cancel_crud(cx);
                    window.focus(&this.explorer.focus, cx);
                } else if was_held {
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &CutFile, _, cx| {
                this.explorer.hold_selected(false, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyFile, _, cx| {
                this.explorer.hold_selected(true, cx);
            }))
            .on_action(cx.listener(|this, _: &PasteFile, _, cx| {
                this.paste(cx);
            }))
            .on_action(cx.listener(|this, _: &RenameFile, _, cx| {
                if let Some(entry) = this.explorer.selected_entry(&this.state, cx) {
                    this.explorer.start_rename(entry.resource, entry.name, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyFilePath, _, cx| {
                if let Some((project_id, entry)) = this.selected_with_project(cx) {
                    copy_full_path(&this.state, &project_id, &entry, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RevealFile, _, cx| {
                if let Some((project_id, entry)) = this.selected_with_project(cx) {
                    hand_to_system(&this.state, &project_id, &entry, reveal_path_in_folder, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteEntry, _, cx| {
                if let Some(entry) = this.explorer.selected_entry(&this.state, cx) {
                    let is_folder = entry.kind == "directory";
                    this.request_trash(entry.resource, is_folder, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event, window, cx| {
                if !this.explorer.focus.is_focused(window) {
                    return;
                }
                if asks_for_menu(event) {
                    this.open_menu_of_selected(cx);
                } else if !this.explorer.press_key(&this.state, event, cx) {
                    return;
                }
                cx.stop_propagation();
            }))
            .flex_1()
            .min_h_0()
            .child(side_bar_title("Explorer"))
            .child(
                v_flex()
                    .min_h_0()
                    .when(files_open, |pane| pane.flex_grow(3.0).flex_basis(px(0.0)))
                    .when_some(first_root, |pane, resource| {
                        pane.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                window.focus(&this.explorer.focus, cx);
                                this.explorer.selected_resource = None;
                                cx.emit(EditorRailEvent::OpenFileMenu(FileMenu {
                                    target: MenuTarget::TreeEntry {
                                        resource: resource.clone(),
                                        is_dir: true,
                                    },
                                    position: event.position,
                                }));
                                cx.notify();
                            }),
                        )
                    })
                    .child(files_header)
                    .when_some(crud_banner, |pane, banner| pane.child(banner))
                    .when(files_open, |pane| {
                        pane.child(
                            v_flex()
                                .id("rail-explorer-files")
                                .debug_selector(|| "explorer-list".to_owned())
                                .flex_1()
                                .min_h_0()
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .when(
                                    has_focus
                                        && has_user_project
                                        && self.selected_resource.is_none()
                                        && !lands_on_top,
                                    |files| files.border_color(palette.accent.opacity(0.45)),
                                )
                                .when(lands_on_top, |files| files.border_color(palette.accent))
                                .on_drag_move(cx.listener(|this, event, window, cx| {
                                    this.explorer.drag_over_files(event, window, cx);
                                }))
                                .on_drop(cx.listener(|this, drag, _, cx| {
                                    this.drop_on_files(drag, cx);
                                }))
                                .child(body),
                        )
                    }),
            )
            .when(has_user_project, |view| {
                view.child(rail.outline.clone())
                    .child(rail.timeline.clone())
            })
            .into_any_element()
    }
}

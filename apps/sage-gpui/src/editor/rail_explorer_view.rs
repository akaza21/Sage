//! Explorer rail view rendering: header actions, multi-root sections, and file tree.

use gpui::{AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_domain::resource::ResourceRef;

use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::theme::SagePalette;

use super::dir_tree::TreeRow;
use super::rail::{EditorRail, EditorRailEvent, active_tab_resource};
use super::rail_explorer::{ExplorerState, OpenToTheSide};
use super::rail_rows::{
    notice_text, pane_header, render_no_folder_empty_state, render_tree_row, side_bar_title,
};
use crate::file_actions::{FileMenu, MenuTarget};
use crate::ui::ghost_icon_button;

impl ExplorerState {
    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        let st = rail.state.read(cx);
        let active_res = active_tab_resource(st);
        let has_user_project = st.active_project.is_some() && !st.is_active_project_private();
        let roots = if has_user_project {
            st.active_project
                .as_ref()
                .map(|p| p.roots.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let multi_root = roots.len() > 1;
        let mut hit_cap = false;
        let mut sections: Vec<(String, Vec<TreeRow>)> = Vec::new();
        for root in &roots {
            let mut rows = Vec::new();
            self.tree.collect_rows(&root.id, &mut rows, &mut hit_cap);
            sections.push((root.name.clone(), rows));
        }
        let total_rows: usize = sections.iter().map(|(_, r)| r.len()).sum();

        let folder_name = st
            .active_project
            .as_ref()
            .filter(|_| has_user_project)
            .map_or_else(|| "No Folder Opened".to_owned(), |p| p.name.clone());
        let files_header = h_flex()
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
                        bar.child(
                            ghost_icon_button("exp-new-file", AssetIcon::FilePlus, "New File")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explorer.start_new_file(&this.state, cx);
                                })),
                        )
                        .child(
                            ghost_icon_button(
                                "exp-new-folder",
                                AssetIcon::FolderPlus,
                                "New Folder",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explorer.start_new_folder(&this.state, cx);
                            })),
                        )
                        .child(
                            ghost_icon_button(
                                "exp-collapse-all",
                                AssetIcon::ChevronsDownUp,
                                "Collapse All Folders",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explorer.collapse_all(cx);
                            })),
                        )
                    })
                    .child(
                        ghost_icon_button(
                            "rail-explorer-refresh",
                            IconName::RefreshCw,
                            "Refresh files",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.explorer.refresh(&this.state, cx);
                        })),
                    ),
            );

        let crud_banner = self.render_crud_banner(palette, cx);
        let body = if let Some(err) = self.tree.error() {
            notice_text(err.to_owned(), palette.danger)
        } else if self.tree.is_loading() && total_rows == 0 {
            div()
                .p_3()
                .child(crate::loading::render_list_skeleton(
                    "editor-explorer-skeleton",
                    5,
                    palette,
                    true,
                ))
                .into_any_element()
        } else if !has_user_project {
            render_no_folder_empty_state(rail.state.clone(), palette)
        } else if total_rows == 0 {
            notice_text("This folder is empty.".into(), palette.text_muted)
        } else {
            let mut list = v_flex().flex_1().min_h_0().py_1().gap(px(1.0));
            let mut idx = 0usize;
            for (root_name, rows) in sections {
                if multi_root {
                    list = list.child(
                        div()
                            .px_2p5()
                            .pt_1p5()
                            .pb_0p5()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_muted)
                            .truncate()
                            .child(root_name),
                    );
                }
                for row in rows {
                    list = list.child(render_tree_row(
                        idx,
                        row,
                        active_res.as_ref(),
                        self.selected_resource.as_ref(),
                        palette,
                        cx,
                    ));
                    idx += 1;
                }
            }
            list.when(hit_cap, |this| {
                this.child(notice_text(
                    format!("Showing first {MAX_EXPLORER_ENTRIES} entries (cap reached)."),
                    palette.text_muted,
                ))
            })
            .overflow_y_scrollbar()
            .id("rail-explorer-scroll")
            .into_any_element()
        };

        let files_open = self.files_open;
        let first_root = roots.first().map(|root| ResourceRef {
            root_id: root.id.clone(),
            relative_path: String::new(),
        });
        let outline = has_user_project.then(|| rail.outline.render(palette, cx));
        v_flex()
            .track_focus(&self.focus)
            .key_context("FileTree")
            .on_action(cx.listener(|this, _: &OpenToTheSide, _, cx| {
                this.explorer.open_selected_beside(&this.state, cx);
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
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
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
                    .when(files_open, |pane| pane.child(body)),
            )
            .children(outline)
            .into_any_element()
    }
}

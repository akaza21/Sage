//! Explorer rail view rendering: header actions, multi-root sections, and file tree.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::theme::SagePalette;

use super::rail::{EditorRail, active_tab_resource};
use super::rail_explorer::ExplorerState;
use super::rail_rows::{TreeRow, notice_text, render_no_folder_empty_state, render_tree_row};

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
            self.collect_tree_rows(&root.id, "", 0, &mut rows, &mut hit_cap);
            sections.push((root.name.clone(), rows));
        }
        let total_rows: usize = sections.iter().map(|(_, r)| r.len()).sum();

        let header = h_flex()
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
                    .child("EXPLORER"),
            )
            .child(
                h_flex()
                    .gap_0p5()
                    .when(has_user_project, |bar| {
                        bar.child(
                            Button::new("exp-new-file")
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Plus)
                                .tooltip("New File")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explorer.start_new_file(&this.state, cx);
                                })),
                        )
                        .child(
                            Button::new("exp-new-folder")
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Folder)
                                .tooltip("New Folder")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explorer.start_new_folder(&this.state, cx);
                                })),
                        )
                        .child(
                            Button::new("exp-collapse-all")
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::ChevronUp)
                                .tooltip("Collapse All Folders")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explorer.collapse_all(cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("rail-explorer-refresh")
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::RefreshCw)
                            .tooltip("Refresh files")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explorer.refresh(&this.state, cx);
                            })),
                    ),
            );

        let crud_banner = self.render_crud_banner(palette, cx);
        let body = if let Some(err) = &self.explorer_error {
            notice_text(err.clone(), palette.danger)
        } else if self.loading && total_rows == 0 {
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

        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .when_some(crud_banner, |d, b| d.child(b))
            .child(body)
            .into_any_element()
    }
}

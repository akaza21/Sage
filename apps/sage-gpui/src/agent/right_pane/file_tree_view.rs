//! Right-side filterable workspace tree renderer (`F2`) for Agent Mode right pane.

use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;

use crate::editor::dir_tree::TreeRow;
use crate::file_actions::{FileContextMenuTarget, system_file_rows};
use crate::file_icons::render_file_icon;
use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::theme::SagePalette;

use super::file_tree::RightPaneFileTree;
use super::{AgentRightPane, notice_row, split_path};
use crate::ui::{ContextMenu, ghost_icon_button};

const FILES_TREE_CTX_MENU_ID: &str = "rp-files-tree-ctx";

pub(super) fn render_files_tree_context_menu(
    pane: &AgentRightPane,
    window: &mut Window,
    cx: &mut Context<AgentRightPane>,
) -> Option<AnyElement> {
    let target = pane.file_context_menu.clone()?;
    let ent = cx.entity();
    let (palette, host_id, host_os) = {
        let s = pane.state.read(cx);
        (s.palette(), s.active_host_id(), s.active_host_os())
    };
    let menu = ContextMenu {
        id: FILES_TREE_CTX_MENU_ID,
        width: 200.0,
        groups: vec![system_file_rows(
            &pane.state,
            host_id,
            host_os,
            &target.project_id,
            &target.resource,
            target.is_dir,
        )],
        at: target.position.into(),
        host_bounds: &pane.root_bounds,
    };
    let close = move |cx: &mut App| {
        ent.update(cx, |this, cx| {
            if this.file_context_menu.take().is_some() {
                cx.notify();
            }
        });
    };
    Some(menu.render(palette, window, close, cx))
}

impl RightPaneFileTree {
    pub(super) fn render(
        &self,
        pane: &AgentRightPane,
        p: &SagePalette,
        cx: &Context<AgentRightPane>,
    ) -> AnyElement {
        let query = self.filter_input.read(cx).value().trim().to_lowercase();
        let (has_project, roots) = {
            let s = pane.state.read(cx);
            let has = s.active_project.is_some() && !s.is_active_project_private();
            let roots = if has {
                s.active_project
                    .as_ref()
                    .map(|pr| pr.roots.clone())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            (has, roots)
        };

        let ent_ref = cx.entity();
        let filter_bar = h_flex()
            .px(px(8.0))
            .py(px(8.0))
            .gap(px(5.0))
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.0))
                    .px(px(8.0))
                    .gap(px(6.0))
                    .rounded(px(999.0))
                    .bg(p.composer)
                    .border_1()
                    .border_color(p.hairline)
                    .items_center()
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(p.text_muted),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.filter_input)
                                .xsmall()
                                .appearance(false)
                                .bordered(false)
                                .text_size(px(12.0))
                                .p_0(),
                        ),
                    ),
            )
            .child(
                ghost_icon_button(
                    "rp-tree-refresh",
                    IconName::RefreshCw,
                    "Refresh workspace tree",
                )
                .on_click(move |_, _, cx| {
                    ent_ref.update(cx, |this, cx| {
                        let st = this.state.clone();
                        this.file_tree.refresh(&st, cx);
                    });
                }),
            );

        let body = if !has_project {
            super::loaders::render_no_project_files_empty(pane.state.clone(), p)
        } else if let Some(err) = self.tree.error() {
            notice_row(err, p)
        } else if !query.is_empty() {
            self.render_filtered_results(pane, &query, p, cx)
        } else if self.tree.is_loading() && self.tree.is_empty() {
            div()
                .px(px(12.0))
                .py(px(10.0))
                .child(crate::loading::render_list_skeleton(
                    "rp-file-tree-skeleton",
                    5,
                    *p,
                    true,
                ))
                .into_any_element()
        } else {
            let mut hit_cap = false;
            let mut rows = Vec::new();
            for root in &roots {
                self.tree.collect_rows(&root.id, &mut rows, &mut hit_cap);
            }
            if rows.is_empty() {
                notice_row("This folder is empty.", p)
            } else {
                let mut list = v_flex()
                    .id("rp-file-tree-scroll")
                    .flex_1()
                    .min_h_0()
                    .px(px(6.0))
                    .pb(px(10.0))
                    .gap(px(1.0))
                    .overflow_y_scrollbar();
                for (idx, row) in rows.into_iter().enumerate() {
                    list = list.child(render_tree_item(idx, row, pane, p, cx));
                }
                if hit_cap {
                    list = list.child(notice_row(
                        &format!("Showing first {MAX_EXPLORER_ENTRIES} entries."),
                        p,
                    ));
                }
                list.into_any_element()
            }
        };

        v_flex()
            .id("rp-workspace-file-tree")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .size_full()
            .bg(p.card)
            .child(filter_bar)
            .child(body)
            .into_any_element()
    }

    fn render_filtered_results(
        &self,
        pane: &AgentRightPane,
        query: &str,
        p: &SagePalette,
        cx: &Context<AgentRightPane>,
    ) -> AnyElement {
        if let Some(err) = &self.index_error {
            let ent = cx.entity();
            return v_flex()
                .p(px(12.0))
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(format!("Could not index files: {err}")),
                )
                .child(
                    Button::new("rp-tree-index-retry")
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label("Retry")
                        .on_click(move |_, _, cx| {
                            ent.update(cx, |this, cx| {
                                let st = this.state.clone();
                                this.file_tree.retry_flat_index(&st, cx);
                            });
                        }),
                )
                .into_any_element();
        }
        if self.index_loading && self.flat_index.is_empty() {
            return notice_row("Filtering files…", p);
        }
        let matches: Vec<&WorkspaceEntry> = self
            .flat_index
            .iter()
            .filter(|e| e.resource.relative_path.to_lowercase().contains(query))
            .take(MAX_EXPLORER_ENTRIES)
            .collect();
        if matches.is_empty() {
            return notice_row("No matching files.", p);
        }
        let mut list = v_flex()
            .id("rp-file-tree-filter-scroll")
            .flex_1()
            .min_h_0()
            .px(px(6.0))
            .pb(px(10.0))
            .gap(px(1.0))
            .overflow_y_scrollbar();
        for (idx, entry) in matches.into_iter().enumerate() {
            let (name, dir) = split_path(&entry.resource.relative_path);
            list = list.child(
                tree_item_shell(("rp-tree-flt", idx), entry, pane, p, cx)
                    .h(px(28.0))
                    .px(px(6.0))
                    .gap(px(6.0))
                    .child(render_file_icon(&entry.resource.relative_path, 13.0, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(p.text_secondary)
                            .child(name.to_owned()),
                    )
                    .when(!dir.is_empty(), |d| {
                        d.child(
                            div()
                                .max_w(px(76.0))
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(p.text_dim)
                                .child(dir.to_owned()),
                        )
                    }),
            );
        }
        list.into_any_element()
    }
}

/// Shared clickable row shell: folders toggle in the tree, files open in Editor mode, and a
/// right-click opens the shared file context menu.
fn tree_item_shell(
    id: (&'static str, usize),
    entry: &WorkspaceEntry,
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let is_dir = entry.kind == "directory";
    let res = entry.resource.clone();
    let (st, ent) = (pane.state.clone(), cx.entity());
    let (res_ctx, ent_ctx) = (res.clone(), ent.clone());
    let rel_for_dbg = res.relative_path.clone();
    let hover = p.row_hover;
    h_flex()
        .id(id)
        .debug_selector(move || format!("rp-tree-entry-{rel_for_dbg}"))
        .rounded(px(6.0))
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
            open_tree_context_menu(&ent_ctx, res_ctx.clone(), is_dir, ev, cx);
        })
        .on_click(move |_, _, cx| {
            let r = res.clone();
            if is_dir {
                ent.update(cx, |this, cx| {
                    let s = this.state.clone();
                    this.file_tree
                        .toggle_dir(&s, r.root_id, r.relative_path, cx);
                });
            } else {
                st.update(cx, |s, cx| s.open_file_in_editor(r, cx));
            }
        })
}

fn render_tree_item(
    idx: usize,
    row: TreeRow,
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let is_dir = row.entry.kind == "directory";
    let color = if row.entry.ignored {
        p.text_dim
    } else {
        p.text_secondary
    };
    tree_item_shell(("rp-tree-row", idx), &row.entry, pane, p, cx)
        .h(px(26.0))
        .pl(px(6.0 + (row.depth as f32) * 14.0))
        .pr(px(6.0))
        .gap(px(5.0))
        .child(if is_dir {
            Icon::new(if row.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(11.0))
            .flex_shrink_0()
            .text_color(p.text_muted)
            .into_any_element()
        } else {
            render_file_icon(&row.entry.resource.relative_path, 13.0, p)
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(color)
                .child(row.entry.name),
        )
        .into_any_element()
}

fn open_tree_context_menu(
    pane: &Entity<AgentRightPane>,
    resource: ResourceRef,
    is_dir: bool,
    ev: &MouseDownEvent,
    cx: &mut App,
) {
    cx.stop_propagation();
    pane.update(cx, |this, cx| {
        if let Some(pid) = this
            .state
            .read(cx)
            .active_project
            .as_ref()
            .map(|p| p.id.clone())
        {
            this.file_context_menu = Some(FileContextMenuTarget {
                project_id: pid,
                resource,
                is_dir,
                position: ev.position,
            });
            cx.notify();
        }
    });
}

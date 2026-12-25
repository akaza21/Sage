//! Right-side filterable workspace tree renderer (`F2`) for Agent Mode right pane.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_domain::project::WorkspaceEntry;

use crate::editor::dir_tree::TreeRow;
use crate::file_actions::{FileContextMenuTarget, system_file_rows};
use crate::file_icons::render_file_icon;
use crate::loading::render_list_skeleton;
use crate::popover::closing;
use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::theme::SagePalette;

use super::file_tree::{RightPaneFileTree, browsable_project};
use super::loaders::search_pill;
use super::{AgentRightPane, notice_row, split_path};
use crate::ui::{ContextMenu, fold_icon, ghost_icon_button, tinted_icon, words};

const FILES_TREE_CTX_MENU_ID: &str = "rp-files-tree-ctx";

pub(super) fn render_files_tree_context_menu(
    pane: &AgentRightPane,
    window: &mut Window,
    cx: &mut Context<AgentRightPane>,
) -> Option<AnyElement> {
    let target = pane.file_context_menu.clone()?;
    let palette = pane.state.read(cx).palette();
    let menu = ContextMenu::new(
        FILES_TREE_CTX_MENU_ID,
        target.position.into(),
        vec![system_file_rows(
            &pane.state,
            &target.project_id,
            &target.resource,
            target.is_dir,
        )],
    )
    .width(200.0);
    let close = closing(&cx.entity(), |pane| pane.file_context_menu.take().is_some());
    Some(menu.render(palette, window, close, cx))
}

impl RightPaneFileTree {
    pub(super) fn render(
        &self,
        pane: &AgentRightPane,
        p: &SagePalette,
        cx: &Context<AgentRightPane>,
    ) -> AnyElement {
        let query = self.query(cx);
        let input = Input::new(&self.filter_input).xsmall().text_size(px(12.0));
        let refresh = ghost_icon_button(
            "rp-tree-refresh",
            IconName::RefreshCw,
            "Refresh workspace tree",
        )
        .on_click(cx.listener(|pane, _, _, cx| pane.file_tree.refresh(&pane.state, cx)));
        let filter = search_pill(input, 12.0, p)
            .flex_1()
            .min_w_0()
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(6.0))
            .border_color(p.hairline);
        let filter_bar = h_flex()
            .p(px(8.0))
            .gap(px(5.0))
            .child(filter)
            .child(refresh);
        let body = if browsable_project(pane.state.read(cx)).is_none() {
            super::loaders::render_no_project_files_empty(pane.state.clone(), p)
        } else if let Some(err) = self.tree.error() {
            notice_row(err, p)
        } else if !query.is_empty() {
            self.render_filtered_results(&query, p, cx)
        } else if self.tree.is_loading() && self.tree.is_empty() {
            let skeleton = render_list_skeleton("rp-file-tree-skeleton", 5, *p, true);
            let skeleton = div().px(px(12.0)).py(px(10.0)).child(skeleton);
            skeleton.into_any_element()
        } else {
            self.render_tree(pane, p, cx)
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

    fn render_tree(
        &self,
        pane: &AgentRightPane,
        p: &SagePalette,
        cx: &Context<AgentRightPane>,
    ) -> AnyElement {
        let mut hit_cap = false;
        let mut rows = Vec::new();
        let project = pane.state.read(cx).active_project.as_ref();
        for root in project.iter().flat_map(|project| &project.roots) {
            self.tree.collect_rows(&root.id, &mut rows, &mut hit_cap);
        }
        if rows.is_empty() {
            return notice_row("This folder is empty.", p);
        }
        let rows =
            (rows.into_iter().enumerate()).map(|(idx, row)| render_tree_item(idx, row, p, cx));
        let cap = format!("Showing first {MAX_EXPLORER_ENTRIES} entries.");
        file_rows("rp-file-tree-scroll")
            .overflow_y_scrollbar()
            .children(rows)
            .children(hit_cap.then(|| notice_row(&cap, p)))
            .into_any_element()
    }

    fn render_filtered_results(
        &self,
        query: &str,
        p: &SagePalette,
        cx: &Context<AgentRightPane>,
    ) -> AnyElement {
        if let Some(err) = &self.index_error {
            let retry = Button::new("rp-tree-index-retry")
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .label("Retry")
                .on_click(cx.listener(|pane, _, _, cx| {
                    pane.file_tree.retry_flat_index(&pane.state, cx);
                }));
            let error = format!("Could not index files: {err}");
            return v_flex()
                .p(px(12.0))
                .gap(px(8.0))
                .child(words(11.5, p.text_muted, error))
                .child(retry)
                .into_any_element();
        }
        if self.index_loading && self.flat_index.is_empty() {
            return notice_row("Filtering files…", p);
        }
        let mut matches = (self.flat_index.iter())
            .filter(|file| file.resource.relative_path.to_lowercase().contains(query))
            .take(MAX_EXPLORER_ENTRIES)
            .peekable();
        if matches.peek().is_none() {
            return notice_row("No matching files.", p);
        }
        let rows = matches.enumerate().map(|(idx, entry)| {
            let (name, dir) = split_path(&entry.resource.relative_path);
            tree_item_shell(("rp-tree-flt", idx), entry, p, cx)
                .h(px(28.0))
                .px(px(6.0))
                .gap(px(6.0))
                .child(render_file_icon(&entry.resource.relative_path, 13.0, p))
                .child(
                    words(12.0, p.text_secondary, name.to_owned())
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .when(!dir.is_empty(), |row| {
                    let dir = words(10.5, p.text_dim, dir.to_owned());
                    row.child(dir.max_w(px(76.0)).truncate())
                })
        });
        file_rows("rp-file-tree-filter-scroll")
            .overflow_y_scrollbar()
            .children(rows)
            .into_any_element()
    }
}

fn file_rows(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_1()
        .min_h_0()
        .px(px(6.0))
        .pb(px(10.0))
        .gap(px(1.0))
}

/// Shared clickable row shell: folders toggle in the tree, files open in Editor mode, and a
/// right-click opens the shared file context menu.
fn tree_item_shell(
    id: (&'static str, usize),
    entry: &WorkspaceEntry,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let is_dir = entry.kind == "directory";
    let (file, clicked) = (entry.resource.clone(), entry.resource.clone());
    let path = file.relative_path.clone();
    let hover = p.row_hover;
    h_flex()
        .id(id)
        .debug_selector(move || format!("rp-tree-entry-{path}"))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |pane, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let project = pane.state.read(cx).active_project.as_ref();
                pane.file_context_menu = project.map(|project| FileContextMenuTarget {
                    project_id: project.id.clone(),
                    resource: clicked.clone(),
                    is_dir,
                    position: event.position,
                });
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |pane, _, _, cx| {
            let file = file.clone();
            if is_dir {
                let (root, path) = (file.root_id, file.relative_path);
                pane.file_tree.toggle_dir(&pane.state, root, path, cx);
            } else {
                pane.state
                    .update(cx, |state, cx| state.open_file_in_editor(file, cx));
            }
        }))
}

fn render_tree_item(
    idx: usize,
    row: TreeRow,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement + use<> {
    let color = if row.entry.ignored {
        p.text_dim
    } else {
        p.text_secondary
    };
    let icon = if row.entry.kind == "directory" {
        let arrow = tinted_icon(fold_icon(row.expanded), 11.0, p.text_muted);
        arrow.flex_shrink_0().into_any_element()
    } else {
        render_file_icon(&row.entry.resource.relative_path, 13.0, p)
    };
    tree_item_shell(("rp-tree-row", idx), &row.entry, p, cx)
        .h(px(26.0))
        .pl(px(6.0 + (row.depth as f32) * 14.0))
        .pr(px(6.0))
        .gap(px(5.0))
        .child(icon)
        .child(
            words(12.0, color, row.entry.name)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
}

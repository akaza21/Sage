use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, IntoElement, ListOffset, Pixels, Role, Stateful, Window, div,
    prelude::*, px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::editor::diff_render::{
    DiffListChrome, render_diff_list, render_diff_notice, render_diff_row,
};
use crate::editor::diff_surface::DiffSurface;
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::changes::{apply_pending_diff_focus, collect_changes};
use super::diff_view::{CODE_PX, NO_HUNKS};
use super::file_list::file_row;

const FILE_ROW_PX: f32 = 34.0;
const FILES_KEPT_ABOVE: f32 = 2.0;

#[derive(Default)]
pub(super) struct OpenFile {
    pub(super) folded: bool,
    reveal_at: Option<Pixels>,
}

impl DiffSurface {
    fn set_rows_around(&mut self, before: usize, after: usize) {
        if (self.diff_rows.start, self.rows_after) == (before, after) {
            return;
        }
        let mut top = self.list_state.logical_scroll_top();
        if top.item_ix >= self.diff_rows.start {
            top.item_ix = top.item_ix - self.diff_rows.start + before;
        }
        (self.diff_rows.start, self.rows_after) = (before, after);
        self.sync_list_len();
        self.list_state.scroll_to(top);
    }
}

impl AgentRightPane {
    pub(super) fn open_change(
        &mut self,
        index: usize,
        row_top: Option<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.selected_change_idx = index;
        self.unsent.picked_file = true;
        self.diff_surface.reset_interaction();
        self.reveal_change(row_top);
        cx.notify();
    }

    pub(super) fn reveal_change(&mut self, row_top: Option<Pixels>) {
        self.open_file.folded = false;
        self.open_file.reveal_at = Some(row_top.unwrap_or(px(FILES_KEPT_ABOVE * FILE_ROW_PX)));
    }

    fn click_change(&mut self, index: usize, cx: &mut Context<Self>) {
        let list = &self.diff_surface.list_state;
        let row = list.bounds_for_item(self.row_of_file(index));
        let top = row.map_or(px(0.0), |row| row.top() - list.viewport_bounds().top());
        if index != self.selected_change_idx {
            let half = list.viewport_bounds().size.height * 0.5;
            return self.open_change(index, Some(top.min(half)), cx);
        }
        self.open_file.folded = !self.open_file.folded;
        self.open_file.reveal_at = Some(top);
        cx.notify();
    }

    fn files_above(&self) -> usize {
        if self.show_file_list {
            self.selected_change_idx
        } else {
            0
        }
    }

    fn row_of_file(&self, index: usize) -> usize {
        if !self.show_file_list || index <= self.selected_change_idx {
            return index.min(self.files_above());
        }
        self.diff_surface.diff_rows.end + index - self.selected_change_idx - 1
    }

    pub(super) fn sync_changes(
        &mut self,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<[FileChange]> {
        apply_pending_diff_focus(self, cx);
        let changes = collect_changes(self.state.read(cx), self.scope);
        self.sync_active_diff(&changes, window, cx);
        self.sync_diff_prepared(expanded);
        self.sync_change_list(changes.len(), expanded);
        changes.into()
    }

    fn sync_change_list(&mut self, files: usize, expanded: bool) {
        if expanded || files == 0 {
            self.open_file.reveal_at = None;
            return self.diff_surface.set_rows_around(0, 0);
        }
        let above = self.files_above();
        let below = if self.show_file_list {
            files - self.selected_change_idx - 1
        } else {
            0
        };
        let has_notice = !self.open_file.folded && self.diff_surface.prepared.is_none();
        self.diff_surface
            .set_rows_around(above + 1 + usize::from(has_notice), below);
        if let Some(top) = self.open_file.reveal_at.take() {
            let hidden = (above as f32 * FILE_ROW_PX - f32::from(top)).max(0.0);
            self.diff_surface.list_state.scroll_to(ListOffset {
                item_ix: (hidden / FILE_ROW_PX) as usize,
                offset_in_item: px(hidden % FILE_ROW_PX),
            });
        }
    }

    fn open_file_is_scrolled_past(&self) -> bool {
        let list = &self.diff_surface.list_state;
        let (top, header) = (list.logical_scroll_top(), self.files_above());
        let is_past =
            top.item_ix > header || (top.item_ix == header && top.offset_in_item > px(0.0));
        is_past && top.item_ix < self.diff_surface.diff_rows.end
    }

    fn render_change_row(
        &self,
        index: usize,
        change: &FileChange,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let is_open = index == self.selected_change_idx && !self.open_file.folded;
        let chevron = if is_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let is_refreshing = is_open && self.is_diff_loading() && self.diff_cache.is_some();
        let hover = p.row_hover;
        let chevron = Icon::new(chevron)
            .size(px(12.0))
            .flex_shrink_0()
            .text_color(p.text_muted);
        file_row(index, change, Some(chevron), self.state.read(cx), p)
            .role(Role::Button)
            .aria_label(change.resource.relative_path.clone())
            .aria_expanded(is_open)
            .tab_index(0)
            .h(px(FILE_ROW_PX))
            .px(px(12.0))
            .bg(p.card)
            .border_b_1()
            .border_color(p.hairline)
            .hover(move |row| row.bg(hover))
            .focus_visible(move |row| row.bg(hover))
            .on_click(cx.listener(move |pane, _, _, cx| pane.click_change(index, cx)))
            .when(is_refreshing, |row| {
                row.child(div().text_color(p.text_muted).child("Refreshing…"))
            })
    }
}

pub(super) fn render_change_list(
    pane: &AgentRightPane,
    changes: Rc<[FileChange]>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (ent, palette) = (cx.entity(), *p);
    let mono = cx.theme().mono_font_family.clone();
    let pinned = pane
        .open_file_is_scrolled_past()
        .then(|| changes.get(pane.selected_change_idx))
        .flatten()
        .map(|change| {
            pane.render_change_row(pane.selected_change_idx, change, p, cx)
                .absolute()
                .top_0()
                .block_mouse_except_scroll()
                .left_0()
                .right_0()
        });
    let chrome = DiffListChrome {
        hscroll_id: "rp-diff-hscroll".into(),
        bg: None,
        code_px: CODE_PX,
        bottom_pad: 0.0,
    };
    let rows = render_diff_list(&pane.diff_surface, chrome, move |row, _, cx| {
        ent.update(cx, |pane, cx| {
            let surface = &pane.diff_surface;
            let diff_rows = surface.diff_rows.clone();
            let above = pane.files_above();
            let file = if row <= above {
                pane.selected_change_idx - above + row
            } else if row >= diff_rows.end {
                pane.selected_change_idx + 1 + row - diff_rows.end
            } else if diff_rows.contains(&row) {
                let ent = cx.entity();
                return render_diff_row(pane, &ent, row - diff_rows.start, CODE_PX, palette, &mono);
            } else {
                let diff = pane.diff_cache.as_ref().map(|(_, diff)| diff);
                let notice = render_diff_notice(pane, &cx.entity(), diff, NO_HUNKS, palette);
                return in_view(pane, notice.unwrap_or_else(|| div().into_any_element()));
            };
            changes.get(file).map_or_else(
                || div().into_any_element(),
                |change| {
                    let row = pane.render_change_row(file, change, &palette, cx);
                    in_view(pane, row.into_any_element())
                },
            )
        })
    });
    v_flex()
        .id("rp-changes-list")
        .relative()
        .flex_1()
        .min_h_0()
        .child(rows)
        .children(pinned)
        .child(Scrollbar::vertical(&pane.diff_surface.list_state))
        .into_any_element()
}

fn in_view(pane: &AgentRightPane, row: AnyElement) -> AnyElement {
    let surface = &pane.diff_surface;
    let width = surface.viewport_w.get();
    let left = (surface.visible_right.get() - width).max(0.0);
    h_flex()
        .ml(px(left))
        .map(|line| {
            if width > 0.0 {
                line.w(px(width))
            } else {
                line.w_full()
            }
        })
        .child(div().flex_1().min_w_0().child(row))
        .into_any_element()
}

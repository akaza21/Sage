use std::cmp::Reverse;
use std::ops::Range;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, ScrollStrategy, SharedString, Task,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::FileEdit;
use sage_core::error::AppError;
use sage_core::time::now_millis;
use sage_git::file_history::FileCommit;

use super::rail_outline::{OpenFile, file_name, pane_below_tree};
use super::rail_rows::{notice_text, pane_header};
use crate::agent::{agent_name, format_relative_age};
use crate::loading::render_list_skeleton;
use crate::shell::display_chat_title;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

const MAX_COMMITS: usize = 50;
const MAX_EDITS: usize = 10;

enum Change {
    Edit(FileEdit),
    Commit(FileCommit),
}

impl Change {
    const fn time(&self) -> i64 {
        match self {
            Self::Edit(edit) => edit.edited_at,
            Self::Commit(commit) => commit.authored_at.saturating_mul(1_000),
        }
    }
}

pub(super) struct Timeline {
    state: Entity<WorkbenchState>,
    open: bool,
    file: Option<OpenFile>,
    git_revision: u64,
    changes: Vec<Change>,
    could_not_read: bool,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
}

impl Timeline {
    pub(super) fn new(state: Entity<WorkbenchState>) -> Self {
        Self {
            state,
            open: false,
            file: None,
            git_revision: 0,
            changes: Vec::new(),
            could_not_read: false,
            scroll: UniformListScrollHandle::new(),
            task: None,
        }
    }

    pub(super) fn follow(
        &mut self,
        file: Option<OpenFile>,
        git_revision: u64,
        cx: &mut Context<Self>,
    ) {
        if self.file == file && self.git_revision == git_revision {
            return;
        }
        if self.file != file {
            self.changes.clear();
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        (self.file, self.git_revision) = (file, git_revision);
        self.read_changes(cx);
    }

    pub(super) fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        self.read_changes(cx);
        cx.notify();
    }

    fn read_changes(&mut self, cx: &mut Context<Self>) {
        self.could_not_read = false;
        let Some((project, file)) = self.file.clone().filter(|_| self.open) else {
            self.task = None;
            return;
        };
        let runtime = self.state.read(cx).runtime.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let edits = runtime.file_edits(&project, &file, MAX_EDITS)?;
                    let commits = runtime.file_commits(&project, &file, MAX_COMMITS)?;
                    Ok::<_, AppError>((edits, commits))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                this.could_not_read = found.is_err();
                let (edits, commits) = found.unwrap_or_default();
                let edits = edits.into_iter().map(Change::Edit);
                this.changes = edits
                    .chain(commits.into_iter().map(Change::Commit))
                    .collect();
                this.changes.sort_by_key(|change| Reverse(change.time()));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn has_unsaved_text(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        let file = self.file.as_ref();
        file.is_some_and(|(project, file)| state.has_dirty_editor_tab(project, file))
    }

    fn render_row(&self, index: usize, palette: SagePalette, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let change = index.checked_sub(usize::from(self.has_unsaved_text(cx)));
        let change = change.and_then(|index| self.changes.get(index));
        let age = change.map_or(SharedString::from("now"), |change| {
            format_relative_age(Some(change.time()), now_millis()).into()
        });
        let (id, icon, title, by) = match change {
            Some(Change::Edit(edit)) => {
                let review = state.editor_review.session.as_ref();
                let title = if review.is_some_and(|review| review.chat_id == edit.chat_id) {
                    "Edited in this chat".into()
                } else {
                    format!("Edited in {}", display_chat_title(&edit.chat_title)).into()
                };
                let agent = agent_name(state, &edit.binding_id).unwrap_or_default();
                (edit.chat_id.clone().into(), AssetIcon::Bot, title, agent)
            }
            Some(Change::Commit(commit)) => (
                SharedString::from(commit.oid.clone()),
                AssetIcon::GitCommitHorizontal,
                SharedString::from(commit.subject.clone()),
                commit.author.clone().into(),
            ),
            None => (
                "unsaved".into(),
                AssetIcon::CircleDot,
                "Unsaved changes".into(),
                "You".into(),
            ),
        };
        let dim = |text: SharedString| {
            div()
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(text)
        };
        let (shown, tip) = (title.clone(), title.clone());
        h_flex()
            .id(id)
            .debug_selector(move || format!("timeline-{shown}"))
            .h(px(22.0))
            .w_full()
            .pl(px(12.0))
            .pr(px(8.0))
            .gap(px(6.0))
            .rounded(px(4.0))
            .hover(move |row| row.bg(palette.row_hover))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(
                Icon::new(icon)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(palette.text_secondary),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(palette.text_primary)
                    .child(title),
            )
            .child(dim(by).max_w(px(96.0)).truncate())
            .child(div().flex_1())
            .child(dim(age))
            .into_any_element()
    }

    fn render_body(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let count = self.changes.len() + usize::from(self.has_unsaved_text(cx));
        let note = if self.file.is_none() {
            "The active editor cannot provide timeline information."
        } else if self.could_not_read {
            "The history of this file could not be read. Close and open the Timeline to try again."
        } else if count > 0 {
            let rows = cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|index| this.render_row(index, palette, cx))
                    .collect::<Vec<_>>()
            });
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("rail-timeline-rows", count, rows)
                        .size_full()
                        .track_scroll(&self.scroll),
                )
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element();
        } else if self.task.is_some() {
            return render_list_skeleton("timeline-loading-skeleton", 3, palette, true)
                .into_any_element();
        } else {
            "This file has no commits and no agent edits yet."
        };
        notice_text(note.into(), palette.text_muted)
    }
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let open = self.open;
        let name = self.file.as_ref().filter(|_| open);
        let name = name.map(|(_, file)| file_name(file).to_owned());
        pane_below_tree(open, palette)
            .child(
                pane_header("rail-pane-timeline", "Timeline", open, palette)
                    .mx_0()
                    .children(name.map(|name| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .pl(px(4.0))
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(name)
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_open(!this.open, cx);
                    })),
            )
            .when(open, |pane| pane.child(self.render_body(palette, cx)))
    }
}

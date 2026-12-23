use gpui::{
    AnyElement, AppContext as _, Context, Entity, SharedString, Task, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;

use super::rail_outline::{OpenFile, file_name, pane_below_tree};
use super::rail_rows::{notice_text, pane_header};
use crate::agent::{agent_name, format_relative_age};
use crate::loading::render_list_skeleton;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

const MAX_COMMITS: usize = 50;
const MAX_EDITS: usize = 10;

struct Change {
    id: SharedString,
    icon: AssetIcon,
    title: SharedString,
    by: SharedString,
    at: i64,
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
        }
        (self.file, self.git_revision) = (file, git_revision);
        self.read_changes(cx);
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
                    Ok::<_, sage_core::error::AppError>((edits, commits))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                this.could_not_read = found.is_err();
                let (edits, commits) = found.unwrap_or_default();
                let state = this.state.read(cx);
                let edits = edits.into_iter().map(|edit| Change {
                    id: edit.chat_id.into(),
                    icon: AssetIcon::Bot,
                    title: format!("Edited in {}", edit.chat_title).into(),
                    by: agent_name(state, &edit.binding_id).unwrap_or_default(),
                    at: edit.edited_at,
                });
                let commits = commits.into_iter().map(|commit| Change {
                    id: commit.oid.into(),
                    icon: AssetIcon::GitCommitHorizontal,
                    title: commit.subject.into(),
                    by: commit.author.into(),
                    at: commit.authored_at.saturating_mul(1_000),
                });
                this.changes = edits.chain(commits).collect();
                this.changes.sort_by_key(|change| std::cmp::Reverse(change.at));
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
        let has_unsaved = self.has_unsaved_text(cx);
        if has_unsaved && index == 0 {
            let unsaved = Change {
                id: "unsaved".into(),
                icon: AssetIcon::CircleDot,
                title: "Unsaved changes".into(),
                by: "You".into(),
                at: now_millis(),
            };
            return render_change(&unsaved, unsaved.title.clone(), palette);
        }
        let Some(change) = self.changes.get(index - usize::from(has_unsaved)) else {
            return gpui::Empty.into_any_element();
        };
        let review = self.state.read(cx).editor_review.session.as_ref();
        let title = if review.is_some_and(|review| change.id == review.chat_id) {
            "Edited in this chat".into()
        } else {
            change.title.clone()
        };
        render_change(change, title, palette)
    }

    fn render_body(&self, palette: SagePalette, cx: &mut Context<Self>) -> AnyElement {
        let count = self.changes.len() + usize::from(self.has_unsaved_text(cx));
        let note = if self.file.is_none() {
            "The active editor cannot provide timeline information."
        } else if self.could_not_read {
            "The history of this file could not be read. Close and open the Timeline to try again."
        } else if count > 0 {
            let rows = cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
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
                        this.open = !this.open;
                        this.read_changes(cx);
                        cx.notify();
                    })),
            )
            .when(open, |pane| pane.child(self.render_body(palette, cx)))
    }
}

fn render_change(change: &Change, title: SharedString, palette: SagePalette) -> AnyElement {
    let dim = |text: SharedString| {
        div()
            .flex_shrink_0()
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .child(text)
    };
    let (shown, tip) = (title.clone(), title.clone());
    h_flex()
        .id(change.id.clone())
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
            Icon::new(change.icon)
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
        .child(dim(change.by.clone()).max_w(px(96.0)).truncate())
        .child(div().flex_1())
        .child(dim(
            format_relative_age(Some(change.at), now_millis()).into()
        ))
        .into_any_element()
}

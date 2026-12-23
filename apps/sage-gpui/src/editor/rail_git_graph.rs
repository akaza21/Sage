use gpui::{
    AppContext as _, Context, Entity, Pixels, Point, ScrollStrategy, Subscription, Task,
    UniformListScrollHandle, WeakEntity, point, px,
};
use sage_core::error::AppResult;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_git::commit_graph::{GraphCommit, GraphCursor};

use crate::popover::BoundsCell;
use crate::runtime::BackendRuntime;
use crate::state::{EditorRailTab, WorkbenchState};

use super::rail::EditorRail;
use super::rail_git_graph_lanes::{OpenLanes, RowLanes};

pub(super) const ROW_HEIGHT: f32 = 22.0;
const MAX_LISTED: usize = 10_000;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Repository {
    pub(super) project_id: String,
    pub(super) root_id: String,
}

pub(super) struct ListedCommit {
    pub(super) commit: GraphCommit,
    pub(super) lanes: RowLanes,
}

#[derive(Default)]
struct Listed {
    commits: Vec<ListedCommit>,
    lanes: OpenLanes,
    next: Option<GraphCursor>,
}

impl Listed {
    fn read(
        mut self,
        runtime: &BackendRuntime,
        repository: &Repository,
        count: usize,
    ) -> AppResult<Self> {
        loop {
            let Repository {
                project_id,
                root_id,
            } = repository;
            let page = runtime.commit_graph(project_id, root_id, self.next.take())?;
            for commit in page.commits {
                let lanes = self.lanes.place(&commit);
                self.commits.push(ListedCommit { commit, lanes });
            }
            self.next = page.next;
            if self.next.is_none() || self.commits.len() >= count {
                return Ok(self);
            }
        }
    }
}

pub(super) struct ShownCommit {
    pub(super) oid: String,
    pub(super) at: usize,
    pub(super) files: Option<Result<(Vec<FileChange>, bool), String>>,
}

impl ShownCommit {
    pub(super) fn rows_below(&self) -> usize {
        match &self.files {
            Some(Ok((files, cut))) if !files.is_empty() => files.len() + usize::from(*cut),
            _ => 1,
        }
    }
}

pub(super) enum GraphMenu {
    Commit(String),
    Repositories,
}

pub(super) enum GraphRow {
    Commit(usize),
    BelowCommit(usize),
    End,
}

pub(super) struct CommitGraph {
    pub(super) rail: WeakEntity<EditorRail>,
    pub(super) state: Entity<WorkbenchState>,
    pub(super) open: bool,
    pub(super) repository: Option<Repository>,
    git_revision: Option<u64>,
    pub(super) commits: Vec<ListedCommit>,
    lanes: OpenLanes,
    next: Option<GraphCursor>,
    pub(super) shown: Option<ShownCommit>,
    pub(super) problem: Option<String>,
    pub(super) menu: Option<(GraphMenu, Point<Pixels>)>,
    pub(super) bounds: BoundsCell,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) task: Option<Task<()>>,
    files_task: Option<Task<()>>,
    _state_changed: Subscription,
}

impl CommitGraph {
    pub(super) fn new(
        rail: WeakEntity<EditorRail>,
        state: Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            rail,
            _state_changed: cx.observe(&state, |this, _, cx| this.follow_state(cx)),
            state,
            open: true,
            repository: None,
            git_revision: None,
            commits: Vec::new(),
            lanes: OpenLanes::default(),
            next: None,
            shown: None,
            problem: None,
            menu: None,
            bounds: BoundsCell::default(),
            scroll: UniformListScrollHandle::new(),
            task: None,
            files_task: None,
        }
    }

    pub(super) fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        self.menu = None;
        self.follow_state(cx);
        cx.notify();
    }

    fn follow_state(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let is_seen = self.open
            && !state.sidebar_collapsed
            && state.window_mode == WorkbenchWindowMode::Editor
            && state.editor_rail_tab == EditorRailTab::Git;
        if !is_seen {
            return;
        }
        let project_id = state.active_project.as_ref().map(|project| &project.id);
        let roots = &state.repositories.roots;
        let kept = self.repository.as_ref().filter(|kept| {
            Some(&kept.project_id) == project_id
                && repositories(roots).any(|root| root.root_id == kept.root_id)
        });
        let repository = kept.cloned().or_else(|| {
            Some(Repository {
                project_id: project_id?.clone(),
                root_id: repositories(roots).next()?.root_id.clone(),
            })
        });
        let revision = Some(state.git_revision);
        if repository != self.repository {
            self.show_repository(repository, cx);
        } else if revision != self.git_revision {
            self.look_for_news(false, cx);
        }
        self.git_revision = revision;
    }

    pub(super) fn show_repository(
        &mut self,
        repository: Option<Repository>,
        cx: &mut Context<Self>,
    ) {
        self.repository = repository;
        self.menu = None;
        self.shown = None;
        self.show(Listed::default());
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.look_for_news(true, cx);
    }

    pub(super) fn look_for_news(&mut self, read_all: bool, cx: &mut Context<Self>) {
        self.problem = None;
        self.task = None;
        cx.notify();
        let Some(repository) = self.repository.clone() else {
            return;
        };
        let runtime = self.state.read(cx).runtime.clone();
        let count = self.commits.len();
        self.task = Some(cx.spawn(async move |this, cx| {
            let first = {
                let (runtime, repository) = (runtime.clone(), repository.clone());
                cx.background_spawn(async move { Listed::default().read(&runtime, &repository, 1) })
                    .await
            };
            let is_same = this
                .read_with(cx, |this, _| !read_all && this.starts_like(&first))
                .unwrap_or(true);
            let found = match first {
                _ if is_same => Ok(None),
                Ok(first) if first.next.is_some() && first.commits.len() < count => cx
                    .background_spawn(async move { first.read(&runtime, &repository, count) })
                    .await
                    .map(Some),
                first => first.map(Some),
            };
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match found {
                    Ok(Some(listed)) => this.show(listed),
                    Ok(None) => {}
                    Err(error) => this.problem = Some(error.public_message()),
                }
                cx.notify();
            });
        }));
    }

    fn starts_like(&self, first: &AppResult<Listed>) -> bool {
        first.as_ref().is_ok_and(|first| {
            let shown = self.commits.iter().map(|listed| &listed.commit);
            first.next.is_some()
                == (self.next.is_some() || self.commits.len() > first.commits.len())
                && shown
                    .take(first.commits.len())
                    .eq(first.commits.iter().map(|listed| &listed.commit))
        })
    }

    pub(super) fn read_more(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() || self.problem.is_some() || self.is_full() {
            return;
        }
        let (Some(next), Some(repository)) = (self.next.clone(), self.repository.clone()) else {
            return;
        };
        let runtime = self.state.read(cx).runtime.clone();
        let from = Listed {
            commits: Vec::new(),
            lanes: self.lanes.clone(),
            next: Some(next),
        };
        self.task = Some(cx.spawn(async move |this, cx| {
            let more = cx
                .background_spawn(async move { from.read(&runtime, &repository, 1) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match more {
                    Ok(more) => {
                        this.commits.extend(more.commits);
                        (this.lanes, this.next) = (more.lanes, more.next);
                    }
                    Err(error) => this.problem = Some(error.public_message()),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn is_full(&self) -> bool {
        self.commits.len() >= MAX_LISTED
    }

    pub(super) fn has_more(&self) -> bool {
        self.next.is_some()
    }

    fn show(&mut self, listed: Listed) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let mut offset = handle.offset();
        let top = (f32::from(-offset.y) / ROW_HEIGHT) as usize;
        let at_top = match self.row(top) {
            GraphRow::Commit(at) => self.commits.get(at),
            _ => self.shown.as_ref().and_then(|it| self.commits.get(it.at)),
        };
        let at_top = at_top.filter(|_| top > 0).map(|it| it.commit.oid.clone());
        let old_row = at_top.as_ref().and_then(|oid| self.row_of(oid));

        (self.commits, self.lanes, self.next) = (listed.commits, listed.lanes, listed.next);
        self.shown = self.shown.take().and_then(|mut shown| {
            shown.at = self.position(&shown.oid)?;
            Some(shown)
        });
        let new_row = at_top.as_ref().and_then(|oid| self.row_of(oid));
        if let (Some(old), Some(new)) = (old_row, new_row) {
            offset.y -= px((new as f32 - old as f32) * ROW_HEIGHT);
            handle.set_offset(point(offset.x, offset.y));
        }
    }

    pub(super) fn toggle_commit(&mut self, oid: &str, cx: &mut Context<Self>) {
        self.files_task = None;
        cx.notify();
        let was_shown = self.shown.take().is_some_and(|shown| shown.oid == oid);
        let (Some(at), Some(repository)) = (self.position(oid), self.repository.clone()) else {
            return;
        };
        if was_shown {
            return;
        }
        let oid = oid.to_owned();
        self.shown = Some(ShownCommit {
            oid: oid.clone(),
            at,
            files: None,
        });
        let runtime = self.state.read(cx).runtime.clone();
        self.files_task = Some(cx.spawn(async move |this, cx| {
            let files = cx
                .background_spawn(async move {
                    runtime.commit_files(&repository.project_id, &repository.root_id, &oid)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.files_task = None;
                if let Some(shown) = &mut this.shown {
                    shown.files = Some(files.map_err(|error| error.public_message()));
                }
                cx.notify();
            });
        }));
    }

    fn position(&self, oid: &str) -> Option<usize> {
        self.commits.iter().position(|it| it.commit.oid == oid)
    }

    fn row_of(&self, oid: &str) -> Option<usize> {
        let at = self.position(oid)?;
        let shown = self.shown.as_ref().filter(|shown| shown.at < at);
        Some(at + shown.map_or(0, ShownCommit::rows_below))
    }

    pub(super) fn row(&self, index: usize) -> GraphRow {
        let at = match &self.shown {
            Some(shown) if index > shown.at => {
                let below = index - shown.at - 1;
                if below < shown.rows_below() {
                    return GraphRow::BelowCommit(below);
                }
                index - shown.rows_below()
            }
            _ => index,
        };
        if at < self.commits.len() {
            GraphRow::Commit(at)
        } else {
            GraphRow::End
        }
    }

    pub(super) fn row_count(&self) -> usize {
        let has_end = self.has_more() || self.problem.is_some();
        self.commits.len()
            + self.shown.as_ref().map_or(0, ShownCommit::rows_below)
            + usize::from(has_end)
    }
}

pub(super) fn repositories(
    roots: &[RootRepositoryStatus],
) -> impl Iterator<Item = &RootRepositoryStatus> {
    roots.iter().filter(|root| root.state == "repository")
}

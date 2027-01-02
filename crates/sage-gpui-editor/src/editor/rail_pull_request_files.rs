//! The files that the open branch changes in its pull request.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Entity, SharedString, Task, UniformListScrollHandle, Window, div,
    prelude::*, px, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::v_flex;
use sage_domain::repository::FileChange;
use sage_workbench_store::{CommittedChange, PullRequestRecord, PullRequestState};

use sage_gpui_core::loading::loading_line;
use sage_gpui_core::state::{Comparison, WorkbenchState, committed_tab_id};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::Labeled as _;
use sage_gpui_core::ui::words;

use super::git_rules::usual_remote;
use super::rail_git_graph_rows::{changed_file_row, note_row, ref_name};
use super::rail_rows::{count_pill, pane_header};

type FoundFiles = Option<(Vec<FileChange>, bool)>;

#[derive(Clone, PartialEq)]
struct Compared {
    project_id: String,
    root_id: String,
    number: u64,
    base: String,
    head: String,
}

impl Compared {
    fn of_open_branch(state: &WorkbenchState) -> Option<Self> {
        let host_id = state.active_host_id();
        let project_id = state.active_project.as_ref()?.id.clone();
        let found = state.runtime.branch_pull_requests(host_id, &project_id);
        let pr_roots = state
            .runtime
            .branch_pull_request_roots(host_id, &project_id);
        let record = pull_request_of_branch(&found, &pr_roots, state.selected_pr_url())?;
        let root_id = pr_roots.get(&record.url)?;
        let (base, head) = record.base_ref.as_ref().zip(record.head_ref.as_ref())?;
        let root = state
            .repositories
            .roots
            .iter()
            .find(|root| root.root_id == *root_id && root.branch.as_ref() == Some(head))?;
        let remote = usual_remote(root)?;
        Some(Self {
            project_id,
            root_id: root.root_id.clone(),
            number: record.number,
            base: format!("refs/remotes/{remote}/{base}"),
            head: format!("refs/heads/{head}"),
        })
    }

    fn change(&self) -> CommittedChange {
        CommittedChange::PullRequest {
            number: self.number,
            base: self.base.clone(),
            head: self.head.clone(),
        }
    }
}

pub(super) fn pull_request_of_branch<'a>(
    found: &'a [PullRequestRecord],
    pr_roots: &HashMap<String, String>,
    preferred_url: Option<&str>,
) -> Option<&'a PullRequestRecord> {
    let mut own = found
        .iter()
        .filter(|it| it.head_ref != it.base_ref && pr_roots.contains_key(&it.url));
    if let Some(url) = preferred_url
        && let Some(picked) = own.clone().find(|it| it.url == url)
    {
        return Some(picked);
    }
    let is_open = |it: &&PullRequestRecord| {
        matches!(it.state, PullRequestState::Open | PullRequestState::Draft)
    };
    let newest = own.clone().next();
    own.find(is_open).or(newest)
}

pub(super) struct PullRequestFiles {
    state: Entity<WorkbenchState>,
    compared: Option<Compared>,
    ref_stamp: Option<u64>,
    files: Option<FoundFiles>,
    is_closed: bool,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
}

impl PullRequestFiles {
    pub(super) fn new(state: Entity<WorkbenchState>) -> Self {
        Self {
            state,
            compared: None,
            ref_stamp: None,
            files: None,
            is_closed: false,
            scroll: UniformListScrollHandle::new(),
            task: None,
        }
    }

    pub(super) fn follow_branch(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let compared = Compared::of_open_branch(state);
        let ref_stamp = compared
            .as_ref()
            .and_then(|compared| state.runtime.repo_stamps(&compared.project_id))
            .map(|(refs, _)| refs);
        if self.compared != compared {
            self.compared = compared;
            self.files = None;
        } else if self.ref_stamp == ref_stamp {
            return;
        }
        self.ref_stamp = ref_stamp;
        self.read_files(cx);
    }

    pub(super) fn read_files(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let runtime = self.state.read(cx).runtime.clone();
        self.task = self.compared.clone().map(|compared| {
            cx.spawn(async move |this, cx| {
                let files = cx.background_spawn(async move {
                    let Compared {
                        project_id,
                        root_id,
                        base,
                        head,
                        ..
                    } = compared;
                    runtime.files_since_base(&project_id, &root_id, &base, &head)
                });
                let files = files.await.inspect_err(|error| {
                    tracing::warn!(%error, "the files of the pull request were not read");
                });
                let _ = this.update(cx, |this, cx| {
                    this.files = Some(files.ok());
                    cx.notify();
                });
            })
        });
    }

    fn file_row(
        &self,
        file: &FileChange,
        compared: &Compared,
        open_tab: Option<&String>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = &file.resource.relative_path;
        let change = compared.change();
        let tab_id = committed_tab_id(&change, &compared.project_id, &file.resource);
        let (project_id, resource) = (compared.project_id.clone(), file.resource.clone());
        let lines = |count: Option<u64>, sign, color| {
            let text = count.map(|count| format!("{sign}{count}"));
            let text = text.map(|text| words(12.0, color, text));
            text.map(gpui::Styled::flex_shrink_0)
        };
        let id = format!("pull-request-file-{path}");
        let sel = id.clone();
        changed_file_row(id, path, open_tab == Some(&tab_id), palette)
            .debug_selector(move || sel.clone())
            .labeled(path.clone())
            .pl(px(12.0))
            .pr(px(12.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                let (project_id, resource) = (project_id.clone(), resource.clone());
                let change = Some(Comparison::Committed(change.clone()));
                this.state.update(cx, |state, cx| {
                    state.open_changes_tab(project_id, resource, change, cx);
                });
            }))
            .children(lines(file.additions, '+', palette.diff_add))
            .children(lines(file.deletions, '−', palette.diff_delete))
            .into_any_element()
    }

    fn render_list(
        &self,
        files: &[FileChange],
        is_cut: bool,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = cx.processor(move |this, rows: std::ops::Range<usize>, _, cx| {
            let (Some(compared), Some(Some((files, _)))) = (&this.compared, &this.files) else {
                return Vec::new();
            };
            let open_tab = this.state.read(cx).active_editor_tab_id.clone();
            let rows = rows.map(|index| match files.get(index) {
                Some(file) => this.file_row(file, compared, open_tab.as_ref(), palette, cx),
                None => {
                    let note = format!("Only the first {} files are listed.", files.len());
                    note_row(note, palette).px(px(12.0)).into_any_element()
                }
            });
            rows.collect()
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .mx(px(4.0))
            .child(
                uniform_list(
                    "pull-request-file-rows",
                    files.len() + usize::from(is_cut),
                    rows,
                )
                .size_full()
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }
}

impl Render for PullRequestFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.state.read(cx).palette();
        let Some(compared) = &self.compared else {
            return div().into_any_element();
        };
        let note = |text: SharedString| {
            let line = div().px(px(16.0)).py(px(4.0)).text_size(ui_px(12.0));
            line.text_color(palette.text_muted)
                .child(text)
                .into_any_element()
        };
        let (count, body) = match &self.files {
            None => (
                None,
                loading_line("pull-request-files-loading", "Loading files…", &palette)
                    .px(px(16.0))
                    .py(px(4.0))
                    .into_any_element(),
            ),
            Some(None) => {
                let base = ref_name(&compared.base);
                let text = format!("Could not compare with {base}. Fetch it, then try again.");
                (None, note(text.into()))
            }
            Some(Some((files, _))) if files.is_empty() => (Some("0".to_owned()), {
                let base = ref_name(&compared.base);
                note(format!("{base} already has the changes of this branch.").into())
            }),
            Some(Some((files, is_cut))) => (
                Some(format!("{}{}", files.len(), if *is_cut { "+" } else { "" })),
                self.render_list(files, *is_cut, palette, cx),
            ),
        };
        let is_open = !self.is_closed;
        let toggle = cx.listener(|this, _, _, cx| {
            this.is_closed = !this.is_closed;
            cx.notify();
        });
        let count = count.map(|count| count_pill(count, palette).ml_auto());
        v_flex()
            .size_full()
            .child(
                pane_header("pull-request-files", "Files", is_open, palette)
                    .pr(px(8.0))
                    .children(count)
                    .on_click(toggle),
            )
            .when(is_open, |view| view.child(body))
            .into_any_element()
    }
}

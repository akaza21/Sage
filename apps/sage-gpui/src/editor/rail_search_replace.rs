use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Entity, FocusHandle, Task, Window};
use gpui_component::input::InputState;
use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;
use sage_workspace::search::replace::{ReplaceSpec, Replacer};

use crate::runtime::{ReplaceReport, ReplacedFile};

use super::code_tab_find::plain_error;
use super::rail::EditorRail;
use super::rail_search::SearchState;
use super::rail_search_filters::{counted, counted_results};
use super::rail_search_results::ResultScope;

type Cx<'a> = Context<'a, EditorRail>;

const DOUBLE_CLICK_GUARD: Duration = Duration::from_millis(500);
const CHANGED_REASON: &str = "it changed in the meantime";
const UNSAVED_REASON: &str = "it has unsaved changes in the editor";

pub(super) struct ReplaceState {
    pub(super) open: bool,
    pub(super) input: Entity<InputState>,
    pub(super) task: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    replace_gen: u64,
    single_replaced_at: Option<Instant>,
    pub(super) question: Option<ReplaceQuestion>,
    pub(super) question_focus: FocusHandle,
    last: Vec<LastReplace>,
}

pub(super) struct ReplaceQuestion {
    scope: ResultScope,
    spec: ReplaceSpec,
    pub(super) title: String,
    pub(super) detail: String,
}

pub(super) struct LastReplace {
    pub(super) project_id: String,
    pub(super) message: String,
    pub(super) skipped: Vec<(ResourceRef, String)>,
    pub(super) undo: Vec<ReplacedFile>,
}

impl ReplaceState {
    pub(super) fn new<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Self {
        Self {
            open: false,
            input: cx.new(|cx| InputState::new(window, cx).placeholder("Replace")),
            task: None,
            cancel: Arc::new(AtomicBool::new(false)),
            replace_gen: 0,
            single_replaced_at: None,
            question: None,
            question_focus: cx.focus_handle(),
            last: Vec::new(),
        }
    }

    pub(super) fn is_replacing(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn clear_question(&mut self) {
        self.question = None;
    }

    pub(super) fn clear_for_project_switch(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.replace_gen = self.replace_gen.wrapping_add(1);
        if let Some(task) = self.task.take() {
            task.detach();
        }
    }

    pub(super) fn last_for(&self, project_id: Option<&str>) -> Option<&LastReplace> {
        let pid = project_id?;
        self.last.iter().rfind(|item| item.project_id == pid)
    }

    pub(super) fn take_last_for(&mut self, project_id: &str) -> Option<LastReplace> {
        let pos = self
            .last
            .iter()
            .rposition(|item| item.project_id == project_id)?;
        Some(self.last.remove(pos))
    }

    fn record_last(&mut self, entry: LastReplace) {
        self.last.retain(|item| item.project_id != entry.project_id);
        if self.last.len() >= 4 {
            self.last.remove(0);
        }
        self.last.push(entry);
    }
}

impl SearchState {
    fn replace_spec(&self, cx: &Cx) -> Option<ReplaceSpec> {
        let replacement = self.replace.input.read(cx).value();
        let query = self.active_query.as_ref().filter(|_| self.replace.open)?;
        Some(query.replacing_with(replacement))
    }

    pub(super) fn refresh_preview(&mut self, cx: &mut Cx) {
        let replacer = self
            .replace_spec(cx)
            .and_then(|spec| Replacer::new(&spec).ok());
        self.results.preview(replacer.as_ref());
        cx.notify();
    }

    pub(super) fn toggle_replace(&mut self, window: &mut Window, cx: &mut Cx) {
        self.replace.open = !self.replace.open;
        self.refresh_preview(cx);
        if self.replace.open {
            self.replace
                .input
                .update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.focus_input(window, cx);
        }
    }

    pub(super) fn can_replace(&self) -> bool {
        self.replace.open
            && !self.is_searching()
            && self.replace.task.is_none()
            && !self.results.groups.is_empty()
    }
}

impl EditorRail {
    pub(super) fn ask_to_replace(
        &mut self,
        scope: ResultScope,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let search = &self.search;
        let Some(spec) = search.replace_spec(cx).filter(|_| search.can_replace()) else {
            return;
        };
        let now = cx.background_executor().now();
        let clicked_before = search.replace.single_replaced_at;
        if clicked_before.is_some_and(|at| now - at < DOUBLE_CLICK_GUARD) {
            return;
        }
        if let ResultScope::Match(..) = scope {
            self.search.replace.single_replaced_at = Some(now);
            return self.replace_results(&scope, spec, cx);
        }
        let results = counted_results(search.results.count(&scope));
        let title = if spec.replacement.is_empty() {
            format!("Remove {results}?")
        } else {
            format!("Replace {results} with “{}”?", spec.replacement)
        };
        let mut detail = "The files change on disk. Undo is in the Search view.".to_owned();
        let unsaved = self.unsaved_files(&scope, cx);
        if !unsaved.is_empty() {
            let named = unsaved.iter().take(5).map(String::as_str);
            let more = unsaved.len().saturating_sub(5);
            detail.push_str(&format!(
                " These have unsaved changes and stay as they are: {}{}.",
                named.collect::<Vec<_>>().join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                },
            ));
        }
        if self.search.truncated {
            detail.push_str(" Only the results listed are replaced. There may be more.");
        }
        self.search.replace.question = Some(ReplaceQuestion {
            scope,
            spec,
            title,
            detail,
        });
        window.focus(&self.search.replace.question_focus, cx);
        cx.notify();
    }

    fn unsaved_files(&self, scope: &ResultScope, cx: &Cx) -> Vec<String> {
        let state = self.state.read(cx);
        let Some(project) = state.active_project.as_ref() else {
            return Vec::new();
        };
        let files = self.search.results.to_replace(scope).into_iter();
        files
            .filter(|(shown, _)| state.has_dirty_editor_tab(&project.id, &shown.resource))
            .map(|(shown, _)| shown.resource.relative_path)
            .collect()
    }

    pub(super) fn answer_question(&mut self, replace: bool, window: &mut Window, cx: &mut Cx) {
        let question = self.search.replace.question.take();
        self.search
            .replace
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        if let Some(question) = question.filter(|_| replace) {
            self.replace_results(&question.scope, question.spec, cx);
        }
        cx.notify();
    }

    fn replace_results(&mut self, scope: &ResultScope, spec: ReplaceSpec, cx: &mut Cx) {
        let state = self.state.read(cx);
        let Some(project_id) = state.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let runtime = state.runtime.clone();
        let (unsaved, files): (Vec<_>, Vec<_>) = self
            .search
            .results
            .to_replace(scope)
            .into_iter()
            .partition(|(shown, _)| state.has_dirty_editor_tab(&project_id, &shown.resource));
        let seq = self.search.seq;
        let cancel = Arc::new(AtomicBool::new(false));
        let replace = &mut self.search.replace;
        replace.cancel = cancel.clone();
        replace.replace_gen = replace.replace_gen.wrapping_add(1);
        let run_gen = replace.replace_gen;
        replace.task = Some(cx.spawn(async move |this, cx| {
            let project = project_id.clone();
            let report = cx
                .background_spawn(async move {
                    runtime.replace_in_files(&project, &spec, files, &cancel)
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                if rail.search.replace.replace_gen == run_gen {
                    rail.search.replace.task = None;
                }
                let report = report.map(|mut report| {
                    report.skipped.extend(
                        unsaved
                            .into_iter()
                            .map(|(shown, _)| (shown.resource, UNSAVED_REASON.to_owned())),
                    );
                    report
                });
                rail.show_replaced(project_id, report, seq, cx);
            });
        }));
        cx.notify();
    }

    pub(super) fn cancel_replace(&mut self, cx: &mut Cx) {
        self.search.replace.cancel.store(true, Ordering::Relaxed);
        cx.notify();
    }

    fn show_replaced(
        &mut self,
        project_id: String,
        report: AppResult<ReplaceReport>,
        seq: u64,
        cx: &mut Cx,
    ) {
        let same_project = self
            .state
            .read(cx)
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id);
        let search = &mut self.search;
        let (message, mut report) = match report {
            Ok(report) if report.cancelled && report.replaced.is_empty() => {
                ("Replace cancelled.".into(), report)
            }
            Ok(report) if report.replaced.is_empty() => ("Nothing was replaced.".into(), report),
            Ok(report) => {
                let count = report.replaced.iter().map(|file| file.count).sum::<u64>();
                let results = counted_results([count as usize, report.replaced.len()]);
                let msg = if report.cancelled {
                    format!("Replace cancelled after {results}.")
                } else {
                    format!("Replaced {results}.")
                };
                (msg, report)
            }
            Err(error) => (plain_error(error), ReplaceReport::default()),
        };
        let results_are_current = same_project && search.seq == seq;
        if results_are_current {
            search.results.apply_replaced(&mut report.replaced);
            search.refresh_preview(cx);
        }
        let toast_msg = (!same_project && !report.replaced.is_empty()).then(|| message.clone());
        search.replace.record_last(LastReplace {
            project_id,
            message,
            skipped: report.skipped,
            undo: report.replaced,
        });
        if same_project && !results_are_current {
            search.rerun_if_ran(&self.state, cx);
        }
        if let Some(msg) = toast_msg {
            crate::ui::toast(&self.state, msg, false, cx);
        }
        cx.notify();
    }

    pub(super) fn undo_replace(&mut self, cx: &mut Cx) {
        let Some(pid) = self
            .state
            .read(cx)
            .active_project
            .as_ref()
            .map(|p| p.id.clone())
        else {
            return;
        };
        let replace = &mut self.search.replace;
        let Some(last) = (replace.task.is_none())
            .then(|| replace.take_last_for(&pid))
            .flatten()
        else {
            return;
        };
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let project_id = last.project_id;
        let (unsaved, files): (Vec<_>, Vec<_>) = last
            .undo
            .into_iter()
            .partition(|file| state.has_dirty_editor_tab(&project_id, &file.resource));
        let total = files.len();
        self.search.replace.replace_gen = self.search.replace.replace_gen.wrapping_add(1);
        let run_gen = self.search.replace.replace_gen;
        self.search.replace.task = Some(cx.spawn(async move |this, cx| {
            let project = project_id.clone();
            let mut kept = cx
                .background_spawn(async move { runtime.undo_replace(&project, files) })
                .await;
            let _ = this.update(cx, |rail, cx| {
                let restored = total - kept.len();
                kept.extend(
                    unsaved
                        .into_iter()
                        .map(|file| (file, UNSAVED_REASON.to_owned())),
                );
                let skipped = kept
                    .iter()
                    .map(|(file, why)| (file.resource.clone(), why.clone()));
                if rail.search.replace.replace_gen == run_gen {
                    rail.search.replace.task = None;
                }
                let same_project = rail
                    .state
                    .read(cx)
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id);
                rail.search.replace.record_last(LastReplace {
                    project_id,
                    message: format!("Put back {}.", counted(restored, "file", "files")),
                    skipped: skipped.collect(),
                    undo: kept
                        .into_iter()
                        .filter(|(_, why)| why != CHANGED_REASON)
                        .map(|(file, _)| file)
                        .collect(),
                });
                if same_project {
                    rail.search.rerun_if_ran(&rail.state, cx);
                } else {
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{IntoElement, Render, TestAppContext, div};

    struct Host(ReplaceState);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn finished_replace_undo_survives_a_b_a_switch_with_lru_capacity_4(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let base = sage_test_support::TestTempDir::new("sage-replace-undo-aba");
        let rt = crate::runtime::BackendRuntime::open_in(base.join("profile")).unwrap();
        let dir_a = base.join("a");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::write(dir_a.join("a.rs"), "let old = 1;\n").unwrap();
        let proj_a = rt.create_project(&dir_a).unwrap().project.unwrap();
        let res = ResourceRef {
            root_id: proj_a.roots[0].id.clone(),
            relative_path: "a.rs".into(),
        };
        let hit = rt
            .search_workspace_detailed(&proj_a.id, "old", &Default::default(), &Default::default())
            .unwrap()
            .matches
            .remove(0);
        let spec = ReplaceSpec {
            query: "old".into(),
            replacement: "new".into(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
            preserve_case: false,
        };
        let shown = sage_workspace::search::replace::ShownMatches {
            resource: res,
            replaced: [((hit.line_number, hit.column_number), true)].into(),
        };
        let rep = rt
            .replace_in_files(
                &proj_a.id,
                &spec,
                vec![(shown, hit.fingerprint)],
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir_a.join("a.rs")).unwrap(),
            "let new = 1;\n"
        );
        let (view, vcx) = cx.add_window_view(|w, cx| Host(ReplaceState::new(w, cx)));
        let empty = |pid: &str| LastReplace {
            project_id: pid.into(),
            message: pid.into(),
            skipped: Vec::new(),
            undo: Vec::new(),
        };
        view.update(vcx, |host, _| {
            host.0.record_last(LastReplace {
                project_id: proj_a.id.clone(),
                message: "Replaced 1 result in 1 file.".into(),
                skipped: Vec::new(),
                undo: rep.replaced,
            });
            host.0.clear_for_project_switch();
            assert!(host.0.last_for(Some("proj-b")).is_none());
            host.0.clear_for_project_switch();
            let kept = host.0.last_for(Some(&proj_a.id)).expect("A undo preserved");
            assert_eq!(
                (kept.message.as_str(), kept.undo.len()),
                ("Replaced 1 result in 1 file.", 1)
            );
            for pid in ["proj-b", "proj-c", "proj-d"] {
                host.0.record_last(empty(pid));
            }
            assert!(host.0.last_for(Some(&proj_a.id)).is_some());
            let taken = host.0.take_last_for(&proj_a.id).unwrap();
            assert!(rt.undo_replace(&proj_a.id, taken.undo).is_empty());
            assert_eq!(
                std::fs::read_to_string(dir_a.join("a.rs")).unwrap(),
                "let old = 1;\n"
            );
            for pid in ["p1", "p2", "p3", "p4"] {
                host.0.record_last(empty(pid));
            }
            assert!(
                host.0.last_for(Some("proj-b")).is_none() && host.0.last_for(Some("p4")).is_some()
            );
        });
    }
}

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Entity, FocusHandle, Task, Window, div, prelude::*, px};
use gpui_component::input::InputState;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;
use sage_workspace::search::replace::{ReplaceSpec, Replacer};

use crate::runtime::{ReplaceReport, ReplacedFile};
use crate::theme::SagePalette;
use crate::ui::{ButtonTone, Dialog, dialog_over_window, ghost_icon_button, text_button};

use super::code_tab_find::plain_error;
use super::rail::EditorRail;
use super::rail_search::SearchState;
use super::rail_search_filters::{counted, counted_results};
use super::rail_search_results::ResultScope;

type Cx<'a> = Context<'a, EditorRail>;

const DOUBLE_CLICK_GUARD: Duration = Duration::from_millis(500);
const UNSAVED_REASON: &str = "it has unsaved changes in the editor";

pub(super) struct ReplaceState {
    pub(super) open: bool,
    pub(super) input: Entity<InputState>,
    task: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    single_replaced_at: Option<Instant>,
    question: Option<ReplaceQuestion>,
    question_focus: FocusHandle,
    last: Option<LastReplace>,
}

struct ReplaceQuestion {
    scope: ResultScope,
    spec: ReplaceSpec,
    title: String,
    detail: String,
}

struct LastReplace {
    project_id: String,
    message: String,
    skipped: Vec<(ResourceRef, String)>,
    undo: Vec<ReplacedFile>,
}

impl ReplaceState {
    pub(super) fn new(window: &mut Window, cx: &mut Cx) -> Self {
        Self {
            open: false,
            input: cx.new(|cx| InputState::new(window, cx).placeholder("Replace")),
            task: None,
            cancel: Arc::new(AtomicBool::new(false)),
            single_replaced_at: None,
            question: None,
            question_focus: cx.focus_handle(),
            last: None,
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
        self.task = None;
        self.last = None;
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

    fn answer_question(&mut self, replace: bool, window: &mut Window, cx: &mut Cx) {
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
        self.search.replace.cancel = cancel.clone();
        self.search.replace.task = Some(cx.spawn(async move |this, cx| {
            let project = project_id.clone();
            let report = cx
                .background_spawn(async move {
                    runtime.replace_in_files(&project, &spec, files, &cancel)
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                rail.search.replace.task = None;
                let report = report.map(|mut report| {
                    let unsaved = unsaved.into_iter();
                    report.skipped.extend(
                        unsaved.map(|(shown, _)| (shown.resource, UNSAVED_REASON.to_owned())),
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
        let results_are_current = search.seq == seq;
        if results_are_current {
            search.results.apply_replaced(&mut report.replaced);
            search.refresh_preview(cx);
        }
        search.replace.last = Some(LastReplace {
            project_id,
            message,
            skipped: report.skipped,
            undo: report.replaced,
        });
        if !results_are_current {
            search.rerun_if_ran(&self.state, cx);
        }
        cx.notify();
    }

    fn undo_replace(&mut self, cx: &mut Cx) {
        let replace = &mut self.search.replace;
        let Some(last) = replace.last.take_if(|_| replace.task.is_none()) else {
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
                rail.search.replace.task = None;
                rail.search.replace.last = Some(LastReplace {
                    project_id,
                    message: format!("Put back {}.", counted(restored, "file", "files")),
                    skipped: skipped.collect(),
                    undo: kept.into_iter().map(|(file, _)| file).collect(),
                });
                rail.search.rerun_if_ran(&rail.state, cx);
            });
        }));
        cx.notify();
    }
}

impl SearchState {
    pub(super) fn render_last_replace(
        &self,
        project_id: Option<&str>,
        palette: SagePalette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let last = self.replace.last.as_ref();
        let last = last.filter(|last| Some(last.project_id.as_str()) == project_id)?;
        Some(
            v_flex()
                .id("search-last-replace")
                .debug_selector(|| "search-last-replace".to_owned())
                .flex_shrink_0()
                .max_h(px(160.0))
                .overflow_y_scroll()
                .mx(px(8.0))
                .mb(px(6.0))
                .p(px(6.0))
                .pl(px(10.0))
                .rounded(px(6.0))
                .bg(palette.fill_soft)
                .text_size(px(12.0))
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .child(div().flex_1().min_w_0().child(last.message.clone()))
                        .when(
                            !last.undo.is_empty() && self.replace.task.is_none(),
                            |row| {
                                row.child(
                                    text_button("search-undo-replace", "Undo", &palette)
                                        .debug_selector(|| "search-undo-replace".to_owned())
                                        .tab_index(0)
                                        .focus_visible(move |button| {
                                            button.bg(palette.row_selected)
                                        })
                                        .on_click(
                                            cx.listener(|rail, _, _, cx| rail.undo_replace(cx)),
                                        ),
                                )
                            },
                        )
                        .child(
                            ghost_icon_button("search-last-close", IconName::Close, "Dismiss")
                                .on_click(cx.listener(|rail, _, _, cx| {
                                    rail.search.replace.last = None;
                                    cx.notify();
                                })),
                        ),
                )
                .children(last.skipped.iter().map(|(resource, reason)| {
                    let name = format!("search-skipped-{}", resource.relative_path);
                    div()
                        .debug_selector(move || name)
                        .text_color(palette.warning)
                        .child(format!("Skipped {}: {reason}.", resource.relative_path))
                }))
                .into_any_element(),
        )
    }

    pub(super) fn render_question(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let question = self.replace.question.as_ref()?;
        let answer = |replace: bool, cx: &mut Cx| {
            let rail = cx.weak_entity();
            move |window: &mut Window, cx: &mut gpui::App| {
                let _ = rail.update(cx, |rail, cx| rail.answer_question(replace, window, cx));
            }
        };
        let dialog = Dialog {
            id: "search-replace-question",
            title: question.title.clone().into(),
            detail: question.detail.clone().into(),
            icon: Icon::new(IconName::TriangleAlert).text_color(palette.warning),
            buttons: Vec::new(),
            focus: self.replace.question_focus.clone(),
            palette,
        }
        .button(
            "search-replace-confirm",
            "Replace",
            ButtonTone::Primary,
            answer(true, cx),
        )
        .button(
            "search-replace-cancel",
            "Cancel",
            ButtonTone::Plain,
            answer(false, cx),
        );
        Some(dialog_over_window(dialog, answer(false, cx), window, cx))
    }
}

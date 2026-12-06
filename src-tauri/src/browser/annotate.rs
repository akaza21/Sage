use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::{BrowserSnapshot, BrowserState, BrowserTabs, page_context::valid_page_context_tab_id};

pub(crate) use sage_acp_service::browser::element;
#[cfg(windows)]
mod native;
#[cfg(not(windows))]
mod portable;
pub(crate) mod selection;
pub(crate) mod zoom;

use selection::{Selection, SelectionView};

pub(crate) const UNAVAILABLE_REASON: Option<&str> = if cfg!(windows) {
    None
} else {
    Some("Annotate needs the WebView2 inspect overlay and is not available on this platform yet")
};

pub(super) fn unavailable_reason(snapshot: &BrowserSnapshot) -> Option<&'static str> {
    UNAVAILABLE_REASON.or((snapshot.loading
        || snapshot.error.is_some()
        || snapshot.committed_url.is_none())
    .then_some("Open a page to annotate"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    On,
    Off,
    Cancel,
    Confirm,
    Frame,
}

pub(crate) fn action(name: &str) -> Option<Action> {
    match name {
        "annotateOn" => Some(Action::On),
        "annotateOff" => Some(Action::Off),
        "annotateCancel" => Some(Action::Cancel),
        "annotateConfirm" => Some(Action::Confirm),
        "annotateFrame" => Some(Action::Frame),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exit {
    Reveal,
    Hidden,
    Closed,
}

pub(crate) trait InspectOverlay {
    fn start(&self, label: &str) -> Result<(), String>;
    fn stop(&self, label: &str, closing: bool) -> Result<(), String>;
    fn pick(
        &self,
        label: &str,
        backend_node_id: u64,
        session_id: Option<&str>,
        freeze: &dyn Fn(),
    ) -> Result<Selection, String>;
    fn pick_selection(
        &self,
        _label: &str,
        _freeze: &dyn Fn(),
    ) -> Result<Option<Selection>, String> {
        Ok(None)
    }
    fn release(&self, label: &str, reveal: bool, resume: bool) -> Result<(), String>;
    fn focus(&self, label: &str, page: bool) -> Result<(), String>;
    fn clear_outline(&self, label: &str) -> Result<(), String>;
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AnnotateChange {
    tab_id: String,
    active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<SelectionView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Annotate {
    mode: Mutex<AnnotateMode>,
    tab: AtomicU64,
    frozen: AtomicU64,
    covered: AtomicU64,
    deferred: AtomicU64,
    zoom_queued: AtomicBool,
}

impl Annotate {
    pub(crate) fn is_annotating(&self, label: &str) -> bool {
        tab_number(label).is_some_and(|number| self.tab.load(Ordering::Acquire) == number)
    }

    pub(crate) fn is_frozen(&self, label: &str) -> bool {
        tab_number(label).is_some_and(|number| self.frozen.load(Ordering::Acquire) == number)
    }

    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows build uses it")
    )]
    pub(crate) fn disable_unless_annotating(&self, label: &str, disable: impl FnOnce()) -> bool {
        let Ok(mode) = self.mode.try_lock() else {
            return false;
        };
        if mode.tab.as_deref() == Some(label) {
            return false;
        }
        disable();
        true
    }

    fn freeze(&self, label: &str) {
        self.frozen
            .store(tab_number(label).unwrap_or(0), Ordering::Release);
    }

    fn pick(
        &self,
        overlay: &impl InspectOverlay,
        label: &str,
        backend_node_id: u64,
        session_id: Option<&str>,
        announce: impl Fn(AnnotateChange),
    ) -> Result<(), String> {
        self.run(announce, |mode| {
            mode.pick(overlay, label, backend_node_id, session_id, &|| {
                self.freeze(label)
            })
        })
    }

    fn run<R>(
        &self,
        announce: impl Fn(AnnotateChange),
        apply: impl FnOnce(&mut AnnotateMode) -> (Vec<AnnotateChange>, Result<R, String>),
    ) -> Result<R, String> {
        let mut mode = self.mode.lock().map_err(|_| "browser unavailable")?;
        let (changes, result) = apply(&mut mode);
        let number = |tab: Option<&str>| tab.and_then(tab_number).unwrap_or(0);
        self.tab
            .store(number(mode.tab.as_deref()), Ordering::Release);
        let frozen = mode
            .pending
            .is_some()
            .then_some(mode.tab.as_deref())
            .flatten();
        self.frozen.store(number(frozen), Ordering::Release);
        changes.into_iter().for_each(announce);
        result
    }
}

fn tab_number(label: &str) -> Option<u64> {
    label
        .strip_prefix("browser-")?
        .parse()
        .ok()
        .filter(|number| *number > 0)
}

#[derive(Default)]
struct AnnotateMode {
    tab: Option<String>,
    pending: Option<Selection>,
    from_selection: bool,
}

impl AnnotateMode {
    fn start_with_selection(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
        freeze: &dyn Fn(),
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        if let Ok(Some(selection)) = overlay.pick_selection(label, freeze) {
            let mut changes = Vec::new();
            if let Some(previous) = self.tab.take() {
                let had_pending = self.pending.take().is_some();
                let was_selection = std::mem::replace(&mut self.from_selection, false);
                if had_pending {
                    let _ = overlay.release(&previous, true, false);
                }
                if previous != label {
                    if !was_selection {
                        let _ = overlay.stop(&previous, false);
                    }
                    changes.push(change(previous, false));
                }
            }
            let mut announced = change(label.to_owned(), true);
            announced.selection = Some(selection.view());
            self.tab = Some(label.to_owned());
            self.pending = Some(selection);
            self.from_selection = true;
            let _ = overlay.focus(label, false);
            changes.push(announced);
            return (changes, Ok(()));
        }
        self.start(overlay, label)
    }

    fn start(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        let mut changes = Vec::new();
        if let Some(previous) = self.tab.take() {
            let was_selection = std::mem::replace(&mut self.from_selection, false);
            if self.pending.take().is_some() {
                let _ = overlay.release(&previous, true, false);
            }
            if previous != label {
                if !was_selection {
                    let _ = overlay.stop(&previous, false);
                }
                changes.push(change(previous, false));
            }
        }
        let started = overlay.start(label);
        if started.is_ok() {
            self.tab = Some(label.to_owned());
            self.from_selection = false;
            changes.push(change(label.to_owned(), true));
        }
        (changes, started)
    }

    fn leave(
        &mut self,
        overlay: &impl InspectOverlay,
        label: &str,
        exit: Exit,
    ) -> (Vec<AnnotateChange>, Result<(), String>) {
        if self.tab.as_deref() != Some(label) {
            return (Vec::new(), Ok(()));
        }
        self.tab = None;
        let was_selection = std::mem::replace(&mut self.from_selection, false);
        let released = match self.pending.take() {
            Some(_) if exit != Exit::Closed => overlay.release(label, exit == Exit::Reveal, false),
            _ => Ok(()),
        };
        let stopped = if was_selection {
            Ok(())
        } else {
            overlay.stop(label, exit == Exit::Closed)
        };
        (vec![change(label.to_owned(), false)], stopped.and(released))
    }
}

fn change(tab_id: String, active: bool) -> AnnotateChange {
    AnnotateChange {
        tab_id,
        active,
        selection: None,
        error: None,
    }
}

pub(super) fn target<T: Clone>(tabs: &BrowserTabs<T>, tab_id: &str) -> Result<T, String> {
    if !valid_page_context_tab_id(tab_id) {
        return Err("invalid browser tab id".into());
    }
    tabs.openable_url(tab_id)?;
    tabs.handle(tab_id)
        .cloned()
        .ok_or("browser tab unavailable".into())
}

pub(crate) async fn set(
    app: AppHandle,
    tab_id: String,
    action: Action,
    comment: Option<String>,
    ordinal: Option<u8>,
) -> Result<Option<serde_json::Value>, String> {
    if !valid_page_context_tab_id(&tab_id) {
        return Err("invalid browser tab id".into());
    }
    if action == Action::On {
        let state = app.state::<BrowserState>();
        let _ = super::residency::ensure_live_tab(&app, &state, &tab_id).await?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<BrowserState>();
        let overlay = overlay_bridge(&state, &app);
        let announce = |change| emit(&app, change);
        match action {
            Action::On => state.annotate.run(announce, |mode| {
                let admitted = state
                    .tabs
                    .lock()
                    .map_err(|_| "browser unavailable".to_owned())
                    .and_then(|tabs| target(&tabs, &tab_id));
                match admitted {
                    Ok(_) => mode.start_with_selection(&overlay, &tab_id, &|| {
                        state.annotate.freeze(&tab_id)
                    }),
                    Err(error) => (Vec::new(), Err(error)),
                }
            }),
            Action::Off => state
                .annotate
                .run(announce, |mode| mode.leave(&overlay, &tab_id, Exit::Reveal)),
            Action::Cancel => {
                let result = state.annotate.run(announce, |mode| {
                    mode.cancel(&overlay, &tab_id, state.annotate.is_covered(&tab_id))
                });
                zoom::show_deferred(&app, &tab_id);
                result
            }
            Action::Confirm => {
                let comment = comment.unwrap_or_default();
                let ordinal = ordinal.ok_or("browser element ordinal rejected")?;
                return value(
                    state
                        .annotate
                        .run(announce, |mode| mode.confirm(&tab_id, ordinal, &comment)),
                )
                .map(Some);
            }
            Action::Frame => {
                return value(
                    state
                        .annotate
                        .run(announce, |mode| (Vec::new(), mode.frame(&tab_id))),
                )
                .map(Some);
            }
        }
        .map(|()| None)
    })
    .await
    .map_err(|_| "browser annotate unavailable".to_owned())?
}

pub(crate) fn pick(app: &AppHandle, label: &str, backend_node_id: u64, session_id: Option<String>) {
    let app = app.clone();
    let label = label.to_owned();
    std::thread::spawn(move || {
        let state = app.state::<BrowserState>();
        let overlay = overlay_bridge(&state, &app);
        let _ = state.annotate.pick(
            &overlay,
            &label,
            backend_node_id,
            session_id.as_deref(),
            |change| emit(&app, change),
        );
    });
}

pub(crate) fn leave(app: &AppHandle, label: &str, exit: Exit) {
    let app = app.clone();
    let label = label.to_owned();
    std::thread::spawn(move || {
        let state = app.state::<BrowserState>();
        let overlay = overlay_bridge(&state, &app);
        let _ = state.annotate.run(
            |change| emit(&app, change),
            |mode| mode.leave(&overlay, &label, exit),
        );
    });
}

fn value(result: Result<impl Serialize, String>) -> Result<serde_json::Value, String> {
    result.and_then(|value| serde_json::to_value(value).map_err(|error| error.to_string()))
}

fn emit(app: &AppHandle, change: AnnotateChange) {
    let _ = app.emit_to("main", "browser:annotate", change);
}

#[cfg(windows)]
pub(super) struct NativeOverlay<'a>(&'a BrowserState, &'a AppHandle);
#[cfg(windows)]
pub(super) fn overlay_bridge<'a>(state: &'a BrowserState, app: &'a AppHandle) -> NativeOverlay<'a> {
    NativeOverlay(state, app)
}
#[cfg(not(windows))]
pub(super) struct PortableOverlay<'a>(&'a BrowserState, &'a AppHandle);
#[cfg(not(windows))]
pub(super) fn overlay_bridge<'a>(
    state: &'a BrowserState,
    app: &'a AppHandle,
) -> PortableOverlay<'a> {
    PortableOverlay(state, app)
}

#[cfg(test)]
#[path = "annotate_tests.rs"]
mod tests;

use std::path::PathBuf;

use tauri::{AppHandle, Manager, Webview};
use tauri_plugin_dialog::DialogExt;

use super::{
    super::BrowserState, PENDING, RESERVED, choice, choice::Step, complete_choice, emit_views,
    planning,
};
use sage_browser::downloads::worker;

pub(super) fn plan_off_thread(
    app: &AppHandle,
    webview: &Webview,
    tab_id: &str,
    id: u64,
    file_name: String,
    mime: Option<String>,
) {
    let worker_app = app.clone();
    let worker_webview = webview.clone();
    let worker_tab = tab_id.to_owned();
    let queued = worker::submit(move || {
        let request = choice::prepare_download(&worker_app, file_name, mime);
        let fallback = request.fallback();
        let saturated = request.fallback();
        let ui_app = worker_app.clone();
        let ui_webview = worker_webview.clone();
        let ui_tab = worker_tab.clone();
        if !planning::submit(request, move |planned| {
            deliver(
                &ui_app,
                &ui_webview,
                &ui_tab,
                id,
                planned.unwrap_or(fallback),
            );
        }) {
            deliver(&worker_app, &worker_webview, &worker_tab, id, saturated);
        }
    });
    if !queued {
        complete_choice(app, tab_id, id, None);
    }
}

fn deliver(app: &AppHandle, webview: &Webview, tab_id: &str, id: u64, planned: choice::Planned) {
    let ui_app = app.clone();
    let ui_webview = webview.clone();
    let ui_tab = tab_id.to_owned();
    on_ui(app, webview, tab_id, id, move || {
        proceed(&ui_app, &ui_webview, &ui_tab, id, planned);
    });
}

fn on_ui(
    app: &AppHandle,
    webview: &Webview,
    tab_id: &str,
    id: u64,
    work: impl FnOnce() + Send + 'static,
) {
    if webview.with_webview(move |_| work()).is_ok() {
        return;
    }
    let fallback_app = app.clone();
    let fallback_tab = tab_id.to_owned();
    if let Err(error) = app.run_on_main_thread(move || {
        complete_choice(&fallback_app, &fallback_tab, id, None);
    }) {
        if let Ok(mut registry) = app.state::<BrowserState>().downloads.lock() {
            registry.settle(id, "error");
        }
        emit_views(app, tab_id);
        tracing::warn!("browser download dispatch failed: {error}");
    }
}

fn proceed(app: &AppHandle, webview: &Webview, tab_id: &str, id: u64, planned: choice::Planned) {
    let choice::Planned { step, revision } = planned;
    let remember = matches!(step, Step::Ask { remember: true, .. });
    let still_pending = PENDING.with_borrow_mut(|pending| {
        pending.get_mut(&id).is_some_and(|download| {
            if remember {
                download.remember = Some(revision);
            }
            true
        })
    });
    if !still_pending {
        complete_choice(app, tab_id, id, None);
        return;
    }
    match step {
        Step::Silent(reservation) => {
            let path = reservation.path().to_owned();
            // Keep the public name claimed while WebView2 writes privately.
            let claimed = app
                .state::<BrowserState>()
                .downloads
                .lock()
                .is_ok_and(|mut registry| registry.record_destination(id, path.clone()));
            if !claimed {
                complete_choice(app, tab_id, id, None);
                return;
            }
            let writer_path = reservation.writer_path().to_owned();
            RESERVED.with_borrow_mut(|reserved| reserved.insert(id, reservation));
            complete_choice(app, tab_id, id, Some(writer_path));
        }
        Step::Ask {
            file_name,
            directory,
            ..
        } => {
            open_save_dialog(app, webview, tab_id, id, file_name, directory);
        }
    }
}

fn open_save_dialog(
    app: &AppHandle,
    webview: &Webview,
    tab_id: &str,
    id: u64,
    file_name: String,
    directory: Option<PathBuf>,
) {
    let picker_app = app.clone();
    let picker_webview = webview.clone();
    let picker_tab = tab_id.to_owned();
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Save browser download")
        .set_file_name(file_name);
    if let Some(directory) = directory {
        dialog = dialog.set_directory(directory);
    }
    dialog.save_file(move |selected| {
        let path = selected.and_then(|file| file.into_path().ok());
        let ui_app = picker_app.clone();
        let ui_tab = picker_tab.clone();
        on_ui(&picker_app, &picker_webview, &picker_tab, id, move || {
            complete_choice(&ui_app, &ui_tab, id, path);
        });
    });
}

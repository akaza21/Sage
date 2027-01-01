use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Task};
use serde_json::{Value, json};

use super::BrowserPane;
use super::cdp_pipe::CdpPipeBus;
use super::warm_start::WorkerOutbox;
use crate::native_dialog::ask_for_paths;
use crate::ui::toast;
const AFTER_INPUT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct FileWindow {
    input_at: Option<Instant>,
    open: Option<Task<()>>,
}

#[derive(Clone, Copy)]
pub(super) struct FileChooser {
    field: i64,
    takes_many: bool,
}

impl CdpPipeBus {
    pub(super) fn watch_file_choosers(&self, session_id: &str, pane: WorkerOutbox) {
        self.set_session_interceptor(
            session_id,
            Arc::new(move |event| {
                if event["method"] == "Page.fileChooserOpened"
                    && let Some(field) = event["params"]["backendNodeId"].as_i64()
                {
                    let takes_many = event["params"]["mode"] == "selectMultiple";
                    let chooser = FileChooser { field, takes_many };
                    pane.push(|batch| batch.file_chooser = Some(chooser));
                }
                None
            }),
        );
    }
}

fn takes_folder(bus: &CdpPipeBus, page: &str, field: i64) -> bool {
    let params = json!({ "backendNodeId": field });
    let node = bus.send_command(Some(page), "DOM.describeNode", params);
    node.is_ok_and(|node| {
        let attributes = node.pointer("/node/attributes").and_then(Value::as_array);
        attributes.is_some_and(|all| all.iter().step_by(2).any(|name| name == "webkitdirectory"))
    })
}

impl BrowserPane {
    pub(super) fn note_person_input(&mut self) {
        self.file_window.input_at = Some(Instant::now());
    }
    pub(super) fn open_file_chooser(
        &mut self,
        chooser: Option<FileChooser>,
        cx: &mut Context<Self>,
    ) {
        let is_asked = (self.file_window.input_at).is_some_and(|at| at.elapsed() < AFTER_INPUT);
        let Some(FileChooser { field, takes_many }) = chooser else {
            return;
        };
        let Some((bus, page)) = self.live_page().filter(|_| is_asked) else {
            return;
        };
        if self
            .file_window
            .open
            .as_ref()
            .is_some_and(|open| !open.is_ready())
        {
            return;
        }
        self.file_window.open = Some(cx.spawn(async move |this, cx| {
            let asking = (bus.clone(), page.clone());
            let folder = cx
                .background_spawn(async move { takes_folder(&asking.0, &asking.1, field) })
                .await;
            let title = if folder {
                "Choose Folder"
            } else {
                "Choose File"
            };
            let answer = cx.update(|cx| ask_for_paths(folder, takes_many, title.into(), cx));
            let result = match answer.await {
                Ok(paths) if paths.is_empty() => {
                    cx.background_spawn(async move { tell_cancelled(&bus, &page, field) })
                        .await;
                    return;
                }
                Ok(paths) => {
                    cx.background_spawn(async move { hand_over(&bus, &page, field, &paths) })
                        .await
                }
                Err(reason) => Err(reason),
            };
            let _ = this.update(cx, |pane, cx| {
                if let Err(reason) = result {
                    let message = format!("The page did not get the file: {reason}");
                    toast(&pane.state, message, true, cx);
                }
            });
        }));
    }
}

fn hand_over(bus: &CdpPipeBus, page: &str, field: i64, paths: &[PathBuf]) -> Result<(), String> {
    let params = json!({ "files": paths, "backendNodeId": field });
    bus.send_command(Some(page), "DOM.setFileInputFiles", params)
        .map(|_| ())
        .map_err(super::chromium::CdpError::into_message)
}

fn tell_cancelled(bus: &CdpPipeBus, page: &str, field: i64) {
    let params = json!({ "backendNodeId": field });
    let Ok(node) = bus.send_command(Some(page), "DOM.resolveNode", params) else {
        return;
    };
    let call = json!({
        "objectId": node["object"]["objectId"],
        "functionDeclaration": "function(){this.dispatchEvent(new Event('cancel',{bubbles:true}))}",
    });
    let _ = bus.send_command(Some(page), "Runtime.callFunctionOn", call);
    let object = json!({ "objectId": node["object"]["objectId"] });
    let _ = bus.send_command(Some(page), "Runtime.releaseObject", object);
}

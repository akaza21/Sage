//! Questions a page asks with `alert`, `confirm`, `prompt` or before it is left.
//!
//! Chromium stops the page until Sage answers, so the pipe reader hands each question to the
//! pane at once, and a command sent to that page waits for the person instead of failing.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, Window, div,
};
use gpui_component::{Icon, IconName, input::Input};
use serde_json::{Value, json};

use super::BrowserPane;
use super::cdp_pipe::{CdpError, CdpPipeBus};
use super::cdp_wire::lock;
use super::omnibox_rules::host_of_url;
use super::warm_start::WorkerOutbox;
use super::worker::SessionWorker;
use crate::shell_shared::keybindings::DismissOverlay;
use crate::theme::SagePalette;
use crate::ui::{ButtonTone, Dialog};

const MAX_MESSAGE_BYTES: usize = 4096;
/// How long a page that is being left gets no more questions through.
const LEAVE_TIME: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Question {
    Alert,
    Confirm,
    Prompt,
    Leave,
}

#[derive(Clone)]
pub(super) struct PageDialog {
    question: Question,
    site: String,
    message: String,
    default_text: String,
    is_new: bool,
}

impl PageDialog {
    fn parse(params: &Value) -> Self {
        let text = |key: &str| {
            let raw = params[key].as_str().unwrap_or("");
            let clean = sage_acp_core::neutralized(raw, true);
            sage_acp_core::clip_display(&clean, MAX_MESSAGE_BYTES)
        };
        Self {
            question: match params["type"].as_str() {
                Some("confirm") => Question::Confirm,
                Some("prompt") => Question::Prompt,
                Some("beforeunload") => Question::Leave,
                _ => Question::Alert,
            },
            site: params["url"]
                .as_str()
                .and_then(host_of_url)
                .unwrap_or_else(|| "This page".to_owned()),
            message: text("message"),
            default_text: text("defaultPrompt"),
            is_new: true,
        }
    }
}

#[derive(Default)]
struct Asked {
    open: Option<Question>,
    closed_at: Option<Instant>,
    leaving_since: Option<Instant>,
    is_loading_next: bool,
    top_frame: Option<String>,
    stayed: bool,
    pane: Option<WorkerOutbox>,
}

impl Asked {
    fn is_top_frame(&self, event: &Value) -> bool {
        self.top_frame.is_some() && event["params"]["frameId"].as_str() == self.top_frame.as_deref()
    }
}

#[derive(Default)]
pub(super) struct PageDialogs(Mutex<Asked>);

impl PageDialogs {
    /// Reads one page event. Returns the answer to send when the page is being left.
    pub(super) fn note(&self, event: &Value) -> Option<(&'static str, Value)> {
        let mut asked = lock(&self.0);
        match event["method"].as_str()? {
            "Page.javascriptDialogOpening" => {
                let dialog = PageDialog::parse(&event["params"]);
                let pane = asked.pane.clone()?;
                let is_leaving = asked
                    .leaving_since
                    .is_some_and(|since| since.elapsed() < LEAVE_TIME);
                if is_leaving || pane.is_closed() {
                    return Some(answer(dialog.question == Question::Leave, None));
                }
                asked.open = Some(dialog.question);
                pane.push(|batch| batch.page_dialog = Some(Some(dialog)));
            }
            "Page.javascriptDialogClosed" if asked.open.take().is_some() => {
                asked.closed_at = Some(Instant::now());
                if let Some(pane) = &asked.pane {
                    pane.push(|batch| batch.page_dialog = Some(None));
                }
            }
            "Page.frameNavigated" if event.pointer("/params/frame/parentId").is_none() => {
                asked.leaving_since = None;
                asked.top_frame = event
                    .pointer("/params/frame/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            "Page.frameStartedNavigating" if asked.is_top_frame(event) => {
                asked.is_loading_next = true;
            }
            "Page.frameStoppedLoading"
                if asked.is_top_frame(event) && std::mem::take(&mut asked.is_loading_next) =>
            {
                asked.leaving_since = None;
            }
            _ => {}
        }
        None
    }
}

fn answer(accept: bool, text: Option<&str>) -> (&'static str, Value) {
    let mut params = json!({ "accept": accept });
    if let Some(text) = text {
        params["promptText"] = json!(text);
    }
    ("Page.handleJavaScriptDialog", params)
}

impl CdpPipeBus {
    pub(super) fn watch_dialogs(&self, session_id: &str, pane: WorkerOutbox) {
        if let Some(slot) = self.session(session_id) {
            lock(&slot.dialogs.0).pane = Some(pane);
        }
    }

    pub(super) fn answer_dialog(&self, session_id: &str, accept: bool, text: Option<&str>) {
        let Some(slot) = self.session(session_id) else {
            return;
        };
        {
            let mut asked = lock(&slot.dialogs.0);
            asked.stayed = asked.open == Some(Question::Leave) && !accept;
        }
        let (method, params) = answer(accept, text);
        let _ = self.send_command_async(Some(session_id), method, params);
    }

    /// Ends an open question, and those that follow it, because the person leaves the page.
    pub(super) fn leave_page(&self, session_id: &str) {
        let Some(slot) = self.session(session_id) else {
            return;
        };
        let open = {
            let mut asked = lock(&slot.dialogs.0);
            if asked.open.is_some() {
                asked.is_loading_next = false;
                asked.leaving_since = Some(Instant::now());
            }
            asked.open
        };
        if let Some(question) = open {
            if question != Question::Leave {
                let _ = self.send_command_async(
                    Some(session_id),
                    "Runtime.terminateExecution",
                    json!({}),
                );
            }
            self.answer_dialog(session_id, question == Question::Leave, None);
        }
    }

    /// The page that was left is gone, or stays because the address led to no page.
    pub(super) fn end_leaving(&self, session_id: &str) {
        if let Some(slot) = self.session(session_id) {
            lock(&slot.dialogs.0).leaving_since = None;
        }
    }

    /// Like [`Self::send_command_timeout`], without waiting for a person to answer the page.
    pub(super) fn send_command_within(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        let (id, payload) = self.encode_command(session_id, method, params);
        let rx = self.write_awaiting_reply(id, payload.as_bytes(), false)?;
        self.wait_for_reply(id, method, &rx, timeout, None)
    }

    /// Whether a question held an open page up during the last `time`.
    pub(super) fn asked_within(&self, session_id: &str, time: Duration) -> bool {
        self.session(session_id).is_some_and(|slot| {
            let asked = lock(&slot.dialogs.0);
            let is_shown = asked.pane.as_ref().is_some_and(|pane| !pane.is_closed());
            is_shown
                && (asked.open.is_some() || asked.closed_at.is_some_and(|at| at.elapsed() < time))
        })
    }

    pub(super) fn take_stayed(&self, session_id: &str) -> bool {
        self.session(session_id)
            .is_some_and(|slot| std::mem::take(&mut lock(&slot.dialogs.0).stayed))
    }
}

impl SessionWorker {
    /// Answers a question that keeps the page from being left.
    pub(super) fn leave_page(&self) {
        if let Some((bus, sid)) = self.live_bus_and_session() {
            bus.leave_page(&sid);
        }
    }
}

impl BrowserPane {
    /// Moves the keyboard into a new question when it was in this pane.
    pub(super) fn sync_page_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.page_dialog.as_mut().filter(|dialog| dialog.is_new) else {
            if self.page_dialog.is_none() && self.dialog_focus.contains_focused(window, cx) {
                window.focus(&self.preview_focus, cx);
            }
            return;
        };
        dialog.is_new = false;
        let is_prompt = dialog.question == Question::Prompt;
        let text = std::mem::take(&mut dialog.default_text);
        let had_keyboard = self.pane_focus.contains_focused(window, cx);
        if had_keyboard {
            window.focus(&self.dialog_focus, cx);
        }
        self.prompt_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            if is_prompt && had_keyboard {
                input.focus(window, cx);
                super::actions::select_all(input, cx);
            }
        });
    }

    pub(super) fn answer_page_dialog(&mut self, accept: bool, cx: &mut Context<Self>) {
        let Some(dialog) = self.page_dialog.take() else {
            return;
        };
        if let Some((bus, session_id)) = self.live_page() {
            let text = (accept && dialog.question == Question::Prompt)
                .then(|| self.prompt_input.read(cx).value());
            bus.answer_dialog(&session_id, accept, text.as_deref());
        }
        cx.notify();
    }
}

pub(super) fn render_page_dialog(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Option<AnyElement> {
    let dialog = pane.page_dialog.as_ref()?;
    let entity = cx.entity();
    let on_answer = |accept: bool| {
        let entity = entity.clone();
        move |_: &mut Window, cx: &mut gpui::App| {
            entity.update(cx, |pane, cx| pane.answer_page_dialog(accept, cx));
        }
    };
    let (title, detail, accept) = match dialog.question {
        Question::Leave => (
            format!("Leave {}?", dialog.site),
            "Changes you made may not be saved.".to_owned(),
            "Leave",
        ),
        _ => (
            format!("{} says", dialog.site),
            dialog.message.clone(),
            "OK",
        ),
    };
    let input = (dialog.question == Question::Prompt)
        .then(|| Input::new(&pane.prompt_input).into_any_element());
    let mut card = Dialog {
        id: "browser-page-dialog",
        title: title.into(),
        detail: detail.into(),
        icon: Icon::new(IconName::Globe),
        buttons: Vec::new(),
        focus: pane.dialog_focus.clone(),
        palette: p,
    };
    if dialog.question != Question::Alert {
        let label = if dialog.question == Question::Leave {
            "Stay"
        } else {
            "Cancel"
        };
        card = card.button(
            "browser-page-dialog-cancel",
            label,
            ButtonTone::Plain,
            on_answer(false),
        );
    }
    let card = card.button(
        "browser-page-dialog-ok",
        accept,
        ButtonTone::Primary,
        on_answer(true),
    );
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.dialog_shade())
            .on_action(cx.listener(|pane, _: &DismissOverlay, _, cx| {
                pane.answer_page_dialog(false, cx);
            }))
            .child(card.card(input))
            .into_any_element(),
    )
}

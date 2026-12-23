use std::fmt::Write as _;

use gpui::{Context, Task};
use sage_acp_core::redact_prose_hiding_paths;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::{load_first_and_latest_prompt, load_thread};
use sage_core::text::clip_utf8;
use sage_ui_model::{RailSessionStatus, project_chat_rail_status};

use crate::runtime::BackendRuntime;
use crate::state::changes::edited_files_in_turns;
use crate::state::citation_format::{MAX_CITATION_LABEL_BYTES, sanitize_single_line_bounded};
use crate::state::threads::latest_result;
use crate::state::{ComposerContextChip, NEW_THREAD_KEY, SurfacePage, WorkbenchState};

const CARRIED_PREFIX: &str = "carried:";
const MAX_PROMPT_BYTES: usize = 2_048;
const MAX_ANSWER_BYTES: usize = 4_096;
const MAX_LISTED_FILES: usize = 20;

pub struct CarriedLoad {
    chat_id: String,
    pub title: String,
    pub error: Option<String>,
    _load: Task<()>,
}

impl CarriedLoad {
    pub fn is_loading(&self) -> bool {
        self.error.is_none()
    }
}

impl ComposerContextChip {
    pub fn is_carried(&self) -> bool {
        self.dedupe_key
            .as_deref()
            .is_some_and(|key| key.starts_with(CARRIED_PREFIX))
    }
}

struct CarriedSummary {
    label: String,
    text: String,
}

impl WorkbenchState {
    pub fn carried_load(&self) -> Option<&CarriedLoad> {
        self.new_thread.carrying.as_ref()
    }

    pub fn continue_in_surface(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(project_id) = self.strict_project_id_for_chat(chat_id) else {
            self.push_toast("This chat could not be found.", true);
            cx.notify();
            return;
        };
        let title = crate::shell::display_chat_title(self.chat_title(chat_id).unwrap_or_default());
        let title = sanitize_single_line_bounded(&title, MAX_CITATION_LABEL_BYTES);
        let in_project = self.projects.iter().any(|p| p.id == project_id);
        self.choose_new_thread_project(in_project.then_some(project_id.as_str()), cx);
        self.new_thread.wants_focus = true;
        self.open_surface_page(SurfacePage::Now, cx);
        let key = carried_key(chat_id);
        let mut chips = self.context_chips_for(NEW_THREAD_KEY).iter();
        if !chips.any(|chip| chip.dedupe_key.as_deref() == Some(&key)) {
            self.load_carried_summary(project_id, chat_id.to_owned(), title, cx);
        }
    }

    fn load_carried_summary(
        &mut self,
        project_id: String,
        chat_id: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let (chat, name) = (chat_id.clone(), title.clone());
        let load = cx.spawn(async move |this, cx| {
            let written = cx
                .background_executor()
                .spawn(async move { write_summary(&runtime, &project_id, &chat, &name) })
                .await;
            let _ = this.update(cx, |s, cx| {
                match written {
                    Ok(summary) => {
                        if let Some(load) = s.new_thread.carrying.take() {
                            s.carry(&load.chat_id, summary, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(load) = &mut s.new_thread.carrying {
                            load.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        });
        self.new_thread.carrying = Some(CarriedLoad {
            chat_id,
            title,
            error: None,
            _load: load,
        });
        cx.notify();
    }

    pub fn retry_carried_summary(&mut self, cx: &mut Context<Self>) {
        if let Some(load) = self.new_thread.carrying.take() {
            self.continue_in_surface(&load.chat_id, cx);
        }
    }

    pub fn write_carried_summary_by_hand(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let load = self.new_thread.carrying.take()?;
        let summary = CarriedSummary {
            label: format!("{} · Your summary", load.title),
            text: String::new(),
        };
        self.carry(&load.chat_id, summary, cx);
        cx.notify();
        let key = carried_key(&load.chat_id);
        let mut chips = self.context_chips_for(NEW_THREAD_KEY).iter();
        chips
            .find(|chip| chip.dedupe_key.as_deref() == Some(&key))
            .map(|chip| chip.id.clone())
    }

    pub fn drop_carried_load(&mut self, cx: &mut Context<Self>) {
        self.new_thread.carrying = None;
        cx.notify();
    }

    fn carry(&mut self, chat_id: &str, summary: CarriedSummary, cx: &mut Context<Self>) {
        let (key, CarriedSummary { label, text }) = (carried_key(chat_id), summary);
        self.upsert_deduped_context_chip(NEW_THREAD_KEY, key, label, text, Vec::new(), cx);
    }

    pub(crate) fn edit_carried_summary(
        &mut self,
        chip_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let chips = self.composer_context_chips.get_mut(NEW_THREAD_KEY);
        if let Some(chip) = chips.and_then(|chips| chips.iter_mut().find(|c| c.id == chip_id))
            && chip.payload != text
        {
            let title = chip.label.rsplit_once(" · ").map_or("", |(title, _)| title);
            chip.label = format!("{title} · Your summary");
            chip.payload = text;
            cx.notify();
        }
    }

    pub(crate) fn take_new_thread_focus(&mut self) -> bool {
        std::mem::take(&mut self.new_thread.wants_focus)
    }
}

fn carried_key(chat_id: &str) -> String {
    format!("{CARRIED_PREFIX}{chat_id}")
}

fn write_summary(
    runtime: &BackendRuntime,
    project_id: &str,
    chat_id: &str,
    title: &str,
) -> Result<CarriedSummary, String> {
    let project = SageProjectId::parse(project_id).map_err(|error| error.to_string())?;
    let chat = SageChatId::parse(chat_id).map_err(|error| error.to_string())?;
    let database = runtime.database();
    let chats = load_thread(database, &project, &chat).map_err(|error| error.to_string())?;
    let [first, latest] =
        load_first_and_latest_prompt(database, &project, &chat).map_err(|e| e.to_string())?;
    let main = &chats[..chats.len().min(1)];
    let result = latest_result(main);
    let turns = chats.iter().flat_map(|chat| &chat.work).map(Vec::as_slice);
    let files = edited_files_in_turns(turns);
    if first.is_none() && result.is_none() && files.is_empty() {
        return Err("it has no messages yet".to_owned());
    }

    let mut text = format!(
        "This is a summary of an earlier Sage thread, \"{title}\". It is background for the \
         request below, which starts a new thread."
    );
    let working = main.iter().any(|chat| {
        let rail = project_chat_rail_status(chat.member.status.latest_turn.as_ref());
        rail.status == RailSessionStatus::Working
    });
    if working {
        text.push_str(" That thread was still working when this was put together.");
    }
    let mut section = |heading: &str, body: &str, limit: usize| {
        let _ = write!(text, "\n\n{heading}:\n{}", shorten(body, limit));
    };
    if let Some(first) = &first {
        section("First request", first, MAX_PROMPT_BYTES);
    }
    if let Some(latest) = latest.filter(|latest| first.as_ref() != Some(latest)) {
        section("Latest request", &latest, MAX_PROMPT_BYTES);
    }
    if let Some(result) = &result {
        let heading = if result.failed {
            "It stopped with an error"
        } else {
            "Last answer"
        };
        section(heading, &result.text, MAX_ANSWER_BYTES);
    }
    if !files.is_empty() {
        text.push_str("\n\nFiles changed in that thread:");
        for file in files.iter().take(MAX_LISTED_FILES) {
            let _ = write!(text, "\n- {}", file.resource.relative_path);
        }
        if files.len() > MAX_LISTED_FILES {
            let _ = write!(text, "\n- and {} more", files.len() - MAX_LISTED_FILES);
        }
    }
    let carried_files = match files.as_slice() {
        [] => String::new(),
        [file] => {
            let name = file.resource.relative_path.rsplit(['/', '\\']).next();
            format!(" + {}", name.unwrap_or(&file.resource.relative_path))
        }
        files => format!(" + {} files", files.len()),
    };
    Ok(CarriedSummary {
        label: format!("{title} · Summary{carried_files}"),
        text,
    })
}

fn shorten(text: &str, limit: usize) -> String {
    let private = redact_prose_hiding_paths("carriedSummary", text, text.len().max(limit))
        .unwrap_or_else(|_| "[left out]".to_owned());
    if private.len() <= limit {
        return private;
    }
    let half = limit / 2;
    let mut tail = private.len() - half;
    while !private.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}\n[…]\n{}", clip_utf8(&private, half), &private[tail..])
}

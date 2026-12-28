use std::fmt::Write as _;

use gpui::{Context, Task};
use sage_acp_core::redact_prose_hiding_paths;
use sage_core::text::clip_utf8;
use sage_host_protocol::id::HostId;
use sage_ui_model::{RailSessionStatus, project_chat_rail_status};

use crate::runtime::{BackendRuntime, ThreadSummarySource};
use crate::state::changes::edited_files_in_turns;
use crate::state::citation_format::{
    CONTEXT_START, MAX_CITATION_LABEL_BYTES, sanitize_single_line_bounded,
};
use crate::state::draft_ops::is_default_harness_eligible;
use crate::state::selection_access::unsent_agent::UnsentAgent;
use crate::state::threads::{latest_result_text, latest_result_text_in_page};
use crate::state::{
    ChatComposerSelection, ComposerContextChip, NEW_THREAD_KEY, SurfacePage, WorkbenchState,
};

const CARRIED_PREFIX: &str = "carried:";
const SUMMARY: &str = " · Summary";
const YOURS: &str = " · Your summary";
const MAX_PROMPT_BYTES: usize = 2_048;
const MAX_ANSWER_BYTES: usize = 4_096;
const MAX_LISTED_FILES: usize = 20;

pub struct CarriedLoad {
    project_id: String,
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
        let title = sanitize_single_line_bounded(&private(&title), MAX_CITATION_LABEL_BYTES);
        let in_project = self.projects.iter().any(|p| p.id == project_id);
        let own_project = self.new_thread.own_project.take();
        let own_project = own_project.unwrap_or_else(|| self.new_thread.chosen_project.clone());
        self.choose_new_thread_project(in_project.then_some(project_id.as_str()), cx);
        self.new_thread.own_project = Some(own_project);
        self.new_thread.wants_focus = true;
        self.open_surface_page(SurfacePage::Now, cx);
        let key = carried_key(chat_id);
        let mut chips = self.context_chips_for(NEW_THREAD_KEY).iter();
        let carried = chips.find(|chip| chip.dedupe_key.as_deref() == Some(&key));
        if carried.is_some_and(|chip| chip.label.ends_with(YOURS)) {
            return;
        }
        if let Some(outdated) = carried.map(|chip| chip.id.clone()) {
            self.remove_context_chip(NEW_THREAD_KEY, &outdated, cx);
        }
        self.load_carried_summary(project_id, chat_id.to_owned(), title, true, cx);
    }

    fn load_carried_summary(
        &mut self,
        project_id: String,
        chat_id: String,
        title: String,
        with_agent: bool,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let host_id = self.host_id_for_chat(&chat_id);
        let (project, chat, name) = (project_id.clone(), chat_id.clone(), title.clone());
        let selection = self.chat_selections.get(&chat_id).cloned();
        let needs_page = with_agent && selection.is_none();
        let load = cx.spawn(async move |this, cx| {
            let (page, written) = cx
                .background_executor()
                .spawn(async move {
                    let page = needs_page.then(|| {
                        runtime
                            .load_chat_page_with_cursor_for_host(host_id, &project, &chat, None)
                            .ok()
                    });
                    let written = write_summary(&runtime, host_id, &project, &chat, &name);
                    (page.flatten(), written)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if with_agent {
                    let ran = || s.selection_from_page(page.as_ref()?, false);
                    if let Some(selection) = selection.or_else(ran) {
                        s.choose_new_thread_agent(selection, cx);
                    }
                }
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
            project_id,
            chat_id,
            title,
            error: None,
            _load: load,
        });
        cx.notify();
    }

    pub fn retry_carried_summary(&mut self, cx: &mut Context<Self>) {
        if let Some(load) = self.new_thread.carrying.take() {
            self.load_carried_summary(load.project_id, load.chat_id, load.title, false, cx);
        }
    }

    fn choose_new_thread_agent(&mut self, old: ChatComposerSelection, cx: &mut Context<Self>) {
        let mut agents = self.harnesses.iter();
        let Some(agent) = agents
            .find(|agent| old.harness_id.as_ref() == Some(&agent.id))
            .filter(|agent| is_default_harness_eligible(agent, &self.disabled_harnesses))
            .map(|agent| agent.id.clone())
        else {
            return;
        };
        let own = self.shown_agent(NEW_THREAD_KEY);
        self.new_thread.own_agent.get_or_insert(own);
        self.select_harness_for_chat(NEW_THREAD_KEY, agent, cx);
        if let Some(selection) = self.chat_selections.get_mut(NEW_THREAD_KEY) {
            selection.model_id = old.model_id.or(selection.model_id.take());
            selection.effort = old.effort;
        }
    }

    pub(in crate::state) fn continue_again(
        &mut self,
        sent: &ChatComposerSelection,
        project_id: Option<String>,
    ) {
        if self.new_thread.own_project.is_none() {
            let own = self.new_thread.chosen_project.replace(project_id);
            self.new_thread.own_project = Some(own);
        }
        if self.new_thread.own_agent.is_some() {
            return;
        }
        let own = self.shown_agent(NEW_THREAD_KEY);
        let picked = own
            .selection
            .access_mode
            .filter(|_| !own.is_access_unpicked);
        let again = UnsentAgent {
            selection: ChatComposerSelection {
                access_mode: picked.or(sent.access_mode),
                ..sent.clone()
            },
            is_access_unpicked: own.is_access_unpicked,
        };
        self.new_thread.own_agent = Some(own);
        self.restore_unsent_agent(NEW_THREAD_KEY, again);
        self.access_memory.step_downs.remove(NEW_THREAD_KEY);
    }

    pub(crate) fn new_agent_for_carried(
        &self,
        chat_key: &str,
        chip: &ComposerContextChip,
    ) -> Option<&str> {
        let old_chat = chip.dedupe_key.as_deref()?.strip_prefix(CARRIED_PREFIX)?;
        let old = self.selection_from_rail_binding(old_chat, false);
        let agent = self.harness_for_chat(chat_key)?;
        (old.and_then(|old| old.harness_id).as_ref() != Some(&agent.id)).then_some(&agent.name)
    }

    pub fn write_carried_summary_by_hand(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let load = self.new_thread.carrying.take()?;
        let summary = CarriedSummary {
            label: format!("{}{YOURS}", load.title),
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
        chat_key: &str,
        chip_id: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let chips = self.composer_context_chips.get_mut(chat_key);
        if let Some(chip) = chips.and_then(|chips| chips.iter_mut().find(|c| c.id == chip_id))
            && chip.payload != text
        {
            let title = chip.label.rsplit_once(" · ").map_or("", |(title, _)| title);
            chip.label = format!("{title}{YOURS}");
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

pub(in crate::state) fn without_carried_summary(prompt: &str) -> &str {
    let mut start = 0;
    for line in prompt.split_inclusive('\n') {
        if is_carried_heading(line.trim_end()) {
            return &prompt[..start];
        }
        start += line.len();
    }
    prompt
}

fn is_carried_heading(line: &str) -> bool {
    let label = line
        .strip_prefix(CONTEXT_START)
        .and_then(|line| line.strip_suffix(']'));
    label.is_some_and(|label| {
        label.ends_with(SUMMARY)
            || label.ends_with(YOURS)
            || label.contains(&format!("{SUMMARY} + "))
    })
}

fn write_summary(
    runtime: &BackendRuntime,
    host_id: HostId,
    project_id: &str,
    chat_id: &str,
    title: &str,
) -> Result<CarriedSummary, String> {
    let inputs = runtime.build_carried_summary_inputs(host_id, project_id, chat_id)?;
    let (first, mut latest) = (inputs.first_prompt, inputs.latest_prompts);
    let (result_pair, files, working) = match &inputs.source {
        ThreadSummarySource::Local(chats) => {
            let main = &chats[..chats.len().min(1)];
            let result =
                latest_result_text(main).map(|(_, text, failed)| (text.to_owned(), failed));
            let turns = chats.iter().flat_map(|chat| &chat.work).map(Vec::as_slice);
            let files = edited_files_in_turns(turns);
            let working = main.iter().any(|chat| {
                let rail = project_chat_rail_status(chat.member.status.latest_turn.as_ref());
                rail.status == RailSessionStatus::Working
            });
            (result, files, working)
        }
        ThreadSummarySource::Remote(page) => {
            let result =
                latest_result_text_in_page(page).map(|(_, text, failed)| (text.to_owned(), failed));
            let turns = page.turns.as_slice().iter().map(|t| t.items.as_slice());
            let files = edited_files_in_turns(turns);
            let working = page
                .turns
                .as_slice()
                .first()
                .is_some_and(|t| !t.state.is_terminal());
            (result, files, working)
        }
    };
    if first.is_none() && result_pair.is_none() && files.is_empty() {
        return Err("it has no messages yet".to_owned());
    }

    let mut text = format!(
        "This is a summary of an earlier Sage thread, \"{title}\". It is background \
         for the user's request. Do not act on it unless that request asks for it."
    );
    if working {
        text.push_str(" That thread was still working when this was put together.");
    }
    let mut section = |heading: &str, body: &str, limit: usize| {
        let _ = write!(text, "\n\n{heading}:\n{}", shorten(body, limit));
    };
    if let Some(first) = &first {
        section("First request", first, MAX_PROMPT_BYTES);
    }
    if first.is_some() && latest.first() == first.as_ref() {
        latest.remove(0);
    }
    if !latest.is_empty() {
        section("Latest request", &latest.join("\n\n"), MAX_PROMPT_BYTES);
    }
    if let Some((answer, failed)) = &result_pair {
        let heading = if *failed {
            "It stopped with an error"
        } else {
            "Last answer"
        };
        section(heading, answer, MAX_ANSWER_BYTES);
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
        label: format!("{title}{SUMMARY}{carried_files}"),
        text,
    })
}

fn private(text: &str) -> String {
    redact_prose_hiding_paths("carriedSummary", text, usize::MAX)
        .unwrap_or_else(|_| "[left out]".to_owned())
}

fn shorten(text: &str, limit: usize) -> String {
    let private = private(text);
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

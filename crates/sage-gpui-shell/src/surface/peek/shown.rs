use std::sync::Arc;

use gpui::SharedString;
use sage_acp_store::OpenRequest;
use sage_host_protocol::id::HostId;
use sage_ui_model::HarnessMark;
use sage_workbench_store::PullRequestRecord;

use crate::surface::row_details::RowDetails;
use crate::surface::threads::project_label;
use sage_gpui_chat::agent::{thread_agent, thread_mark};
use sage_gpui_chat::requests::RequestCard;
use sage_gpui_core::state::{HeldAnswer, ThreadSummary, WorkbenchState};
use sage_gpui_core::ui::Status;

#[derive(PartialEq)]
pub(super) struct Shown {
    pub(super) host_id: HostId,
    pub(super) title: SharedString,
    pub(super) project_id: String,
    pub(super) opens: String,
    pub(super) details: RowDetails,
    pub(super) place: SharedString,
    pub(super) mark: Option<HarnessMark>,
    pub(super) agent: Option<SharedString>,
    pub(super) updated_at: i64,
    pub(super) status: Option<Status>,
    pub(super) words_without_status: &'static str,
    pub(super) chat_ids: Vec<String>,
    pub(super) request_host: Option<HostId>,
    pub(super) request: Option<(OpenRequest, RequestCard)>,
    pub(super) sent: Option<SentAnswer>,
    pub(super) summary: Option<Arc<ThreadSummary>>,
    pub(super) error: Option<String>,
    pub(super) pull_requests: Vec<PullRequestRecord>,
    pub(super) branch: Option<SharedString>,
    pub(super) line_counts: bool,
}

#[derive(PartialEq)]
pub(super) struct SentAnswer {
    pub(super) request_id: String,
    pub(super) card: RequestCard,
    pub(super) answer: String,
}

impl SentAnswer {
    fn new(state: &WorkbenchState, held: &HeldAnswer) -> Option<Self> {
        let card = RequestCard::new_for_host(state, held.host_id, &held.request)?;
        let choice = card.choices.iter().find(|c| c.decision == held.decision);
        Some(Self {
            request_id: held.request_id().to_owned(),
            answer: choice
                .filter(|_| held.typed_text().is_none())
                .map_or("Reply", |choice| &choice.label)
                .to_owned(),
            card,
        })
    }
}

impl Shown {
    pub(super) fn new(state: &WorkbenchState, host_id: HostId, thread_id: &str) -> Option<Self> {
        let key = sage_gpui_core::state::ThreadKey::new(host_id, thread_id);
        let row = state.thread_list().row_by_key(&key)?;
        let summary = state.thread_summary_on_host(host_id, thread_id);
        let mut chat_ids = row.chat_ids.clone();
        if let Some(summary) = summary {
            for id in &summary.chat_ids {
                if !chat_ids.contains(id) {
                    chat_ids.push(id.clone());
                }
            }
        }
        let is_here = |request: &OpenRequest| {
            chat_ids
                .iter()
                .any(|id| id == request.item.chat_id.as_str())
        };
        let mut hosts = vec![row.host_id];
        for side in &row.side_chats {
            if !hosts.contains(&side.host_id) {
                hosts.push(side.host_id);
            }
        }
        let found_request = hosts.into_iter().find_map(|host| {
            let requests = state.open_requests_for_host(host)?;
            requests
                .waiting()
                .find(|request| {
                    is_here(request)
                        && row.host_id_for_chat(request.item.chat_id.as_str()) == host
                        && !state
                            .open_requests
                            .is_answering(request.request_id.as_str())
                })
                .and_then(|request| {
                    Some((
                        host,
                        request.clone(),
                        RequestCard::new_for_host(state, host, request)?,
                    ))
                })
        });
        let (request_host, request) = match found_request {
            Some((host, req, card)) => (Some(host), Some((req, card))),
            None => (None, None),
        };
        let held = state.open_requests.held().iter().rev();
        let sent = held
            .filter(|held| {
                is_here(&held.request)
                    && held.host_id == row.host_id_for_chat(held.request.item.chat_id.as_str())
            })
            .find_map(|held| SentAnswer::new(state, held));
        let status = if request.is_none() && sent.is_some() {
            Some(Status::Running)
        } else {
            state.listed_thread_status(row)
        };
        let details = RowDetails::new(state);
        let shows = &state.sidebar_enrichment;
        let mut pull_requests: Vec<PullRequestRecord> = Vec::new();
        for linked in state.thread_pull_requests(&chat_ids) {
            if shows.show_pr && pull_requests.iter().all(|known| known.url != linked.url) {
                pull_requests.push(linked.clone());
            }
        }
        let host_name = state.host_display_name(&row.host_id);
        Some(Self {
            host_id: row.host_id,
            title: state.listed_title(&row.thread).into(),
            project_id: row.thread.project_id.clone(),
            opens: state.chat_to_open(thread_id, request.as_ref().map(|(request, _)| request)),
            details,
            place: details.place(project_label(&row.thread), &host_name),
            mark: details.mark(thread_mark(state, &row.thread)),
            agent: details.agent(thread_agent(state, &row.thread)),
            updated_at: row.settled_at,
            status,
            words_without_status: state.words_without_status(row),
            chat_ids,
            request_host,
            request,
            sent,
            summary: summary.cloned(),
            error: state
                .thread_load_error_on_host(host_id, thread_id)
                .map(str::to_owned),
            pull_requests,
            branch: None,
            line_counts: shows.show_diff_stats,
        })
    }

    pub(super) fn request_id(&self) -> Option<&str> {
        let (request, _) = self.request.as_ref()?;
        Some(request.request_id.as_str())
    }
}

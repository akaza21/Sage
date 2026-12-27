use std::sync::Arc;

use gpui::SharedString;
use sage_acp_store::OpenRequest;
use sage_host_protocol::id::HostId;
use sage_ui_model::HarnessMark;
use sage_workbench_store::PullRequestRecord;

use crate::agent::{thread_agent, thread_mark};
use crate::requests::RequestCard;
use crate::shell::display_chat_title;
use crate::state::{HeldAnswer, ThreadSummary, WorkbenchState};
use crate::surface::row_details::RowDetails;
use crate::surface::threads::project_label;
use crate::ui::Status;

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
    pub(super) fn new(state: &WorkbenchState, thread_id: &str) -> Option<Self> {
        let rows = state.thread_list().rows();
        let row = rows.iter().find(|row| row.thread.thread_id == thread_id)?;
        let summary = state.thread_summary(thread_id);
        let chat_ids = summary.map_or(&row.chat_ids, |summary| &summary.chat_ids);
        let is_here = |request: &OpenRequest| {
            chat_ids
                .iter()
                .any(|id| id == request.item.chat_id.as_str())
        };
        let request = state
            .open_requests_for_host(row.host_id)
            .and_then(|requests| {
                requests
                    .waiting()
                    .find(|request| {
                        is_here(request)
                            && !state
                                .open_requests
                                .is_answering(request.request_id.as_str())
                    })
                    .and_then(|request| {
                        Some((
                            request.clone(),
                            RequestCard::new_for_host(state, row.host_id, request)?,
                        ))
                    })
            });
        let held = state.open_requests.held().iter().rev();
        let sent = held
            .filter(|held| held.host_id == row.host_id && is_here(&held.request))
            .find_map(|held| SentAnswer::new(state, held));
        let status = if request.is_none() && sent.is_some() {
            Some(Status::Running)
        } else {
            state.listed_thread_status(row)
        };
        let details = RowDetails::new(state);
        let shows = &state.sidebar_enrichment;
        let mut pull_requests: Vec<PullRequestRecord> = Vec::new();
        for linked in state.thread_pull_requests(chat_ids) {
            if shows.show_pr && pull_requests.iter().all(|known| known.url != linked.url) {
                pull_requests.push(linked.clone());
            }
        }
        let host_name = state.host_display_name(&row.host_id);
        Some(Self {
            host_id: row.host_id,
            title: display_chat_title(&row.thread.title).into(),
            project_id: row.thread.project_id.clone(),
            opens: state.chat_to_open(thread_id, request.as_ref().map(|(request, _)| request)),
            details,
            place: details.place(project_label(&row.thread), &host_name),
            mark: details.mark(thread_mark(state, &row.thread)),
            agent: details.agent(thread_agent(state, &row.thread)),
            updated_at: row.thread.updated_at,
            status,
            words_without_status: state.words_without_status(row),
            chat_ids: chat_ids.clone(),
            request,
            sent,
            summary: summary.cloned(),
            error: state.thread_load_error(thread_id).map(str::to_owned),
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

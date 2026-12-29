use gpui::{AppContext as _, Context, Task};
use sage_acp_protocol::contract::SageTurnId;
use sage_acp_store::AcpChatPage;
use sage_core::error::AppResult;
use sage_domain::repository::FileChange;
use sage_host_runtime::edited_files::EarlierWork;
use sage_ui_model::{SubagentUiState, TranscriptSubagent, add_older_subagents};

use super::WorkbenchState;
use super::changes::{ChatTurnFilter, EditedFiles, chat_edited_files_for_filter};
use crate::runtime::BackendRuntime;

pub(crate) struct EarlierEdits {
    pub(super) oldest_turn: SageTurnId,
    pub(super) in_oldest_turn: EarlierWork,
    pub(super) before_page: EarlierWork,
    pub(super) count: Option<Task<()>>,
}

impl EarlierEdits {
    pub(super) fn files(&self) -> impl Iterator<Item = &FileChange> {
        let before = &self.before_page.files;
        self.in_oldest_turn.files.iter().chain(before)
    }

    /// The subagents of these turns. Whether one from before the page still works is not known.
    pub(super) fn subagents(&self) -> impl Iterator<Item = TranscriptSubagent> {
        let before = self.before_page.subagents.iter().cloned();
        let before = before.map(|mut subagent| {
            if subagent.state.is_active() {
                subagent.state = SubagentUiState::Unknown;
            }
            subagent
        });
        (self.in_oldest_turn.subagents.iter().cloned()).chain(before)
    }

    pub(super) fn fits(&self, turns: &[sage_acp_store::TurnProjection]) -> bool {
        turns.last().is_some_and(|turn| turn.id == self.oldest_turn)
    }
}

impl WorkbenchState {
    pub(super) fn keep_earlier_edits(
        &mut self,
        chat_id: &str,
        page: &AcpChatPage,
        in_oldest_turn: EarlierWork,
        cx: &mut Context<Self>,
    ) {
        let known = self.async_refresh.earlier_edits.remove(chat_id);
        let oldest_turn = match page.turns.as_slice().last() {
            Some(oldest) if !holds_whole_chat(page) => oldest.id.clone(),
            _ => return,
        };
        let shown = self.chat_pages.get(chat_id).map(|chat| &chat.page);
        let newest = |page: &AcpChatPage| page.turns.as_slice().first().map(|turn| turn.id.clone());
        let has_new_turn = shown.and_then(newest) != newest(page);
        let has_failed = |known: &EarlierEdits| known.count.as_ref().is_some_and(Task::is_ready);
        let known = known.filter(|known| !(has_new_turn && has_failed(known)));
        let is_remote = self.active_host_id().is_remote();
        let mut in_oldest_turn = in_oldest_turn;
        let (before_page, count) = match known {
            Some(known) if known.oldest_turn == oldest_turn => {
                if is_remote {
                    in_oldest_turn = known.in_oldest_turn;
                }
                (known.before_page, known.count)
            }
            _ if is_remote => (
                EarlierWork::default(),
                Some(self.count_edits_before(page, cx)),
            ),
            known => {
                match shown.and_then(|shown| edits_before(&oldest_turn, shown, known.as_ref())) {
                    Some(work) => (work, known.and_then(|known| known.count)),
                    None => (
                        EarlierWork::default(),
                        Some(self.count_edits_before(page, cx)),
                    ),
                }
            }
        };
        let earlier = EarlierEdits {
            oldest_turn,
            in_oldest_turn,
            before_page,
            count,
        };
        let edits = &mut self.async_refresh.earlier_edits;
        edits.insert(chat_id.to_owned(), earlier);
    }

    pub(crate) fn earlier_subagents(
        &self,
        chat_id: &str,
    ) -> impl Iterator<Item = TranscriptSubagent> {
        let page = self.chat_pages.get(chat_id).map(|chat| &chat.page);
        let earlier = self.async_refresh.earlier_edits.get(chat_id);
        let earlier = earlier.filter(|it| page.is_some_and(|page| it.fits(page.turns.as_slice())));
        earlier.into_iter().flat_map(EarlierEdits::subagents)
    }

    fn count_edits_before(&self, page: &AcpChatPage, cx: &mut Context<Self>) -> Task<()> {
        let (host_id, runtime, page) = (self.active_host_id(), self.runtime.clone(), page.clone());
        cx.spawn(async move |this, cx| {
            let chat_id = page.chat_id.as_str().to_owned();
            let read = cx.background_spawn(async move {
                let Some(oldest) = page.turns.as_slice().last() else {
                    return Ok(Default::default());
                };
                let (project, chat, oldest) = (&page.project_id, &page.chat_id, &oldest.id);
                if host_id.is_remote() {
                    return runtime.remote_earlier_edits(host_id, project, chat, oldest);
                }
                let before = runtime.engine().edits_before(project, chat, oldest)?;
                Ok::<_, sage_core::error::AppError>((EarlierWork::default(), before))
            });
            let read = read.await;
            let _ = this.update(cx, |s, cx| match read {
                Ok((in_oldest_turn, work)) => {
                    let Some(earlier) = s.async_refresh.earlier_edits.get_mut(&chat_id) else {
                        return;
                    };
                    if host_id.is_remote() {
                        earlier.in_oldest_turn = in_oldest_turn;
                    }
                    let mut edited = EditedFiles::default();
                    edited.add_files(earlier.before_page.files.iter().chain(&work.files), &[]);
                    earlier.before_page.files = edited.into_changes();
                    add_older_subagents(&mut earlier.before_page.subagents, work.subagents);
                    earlier.count = None;
                    s.sync_editor_review_for_chat(&chat_id, false);
                    cx.notify();
                }
                Err(error) => tracing::warn!(%error, "earlier edits of a chat were not read"),
            });
        })
    }
}

fn holds_whole_chat(page: &AcpChatPage) -> bool {
    page.next_cursor.is_none() && page.forked_from.is_none()
}

pub(super) fn edits_in_oldest_turn(
    runtime: &BackendRuntime,
    page: &AcpChatPage,
) -> AppResult<EarlierWork> {
    match page.turns.as_slice().last() {
        Some(oldest) if !holds_whole_chat(page) => {
            let engine = runtime.engine();
            engine.edits_in_turn(&page.project_id, &oldest.id)
        }
        _ => Ok(EarlierWork::default()),
    }
}

fn edits_before(
    turn: &SageTurnId,
    shown: &AcpChatPage,
    known: Option<&EarlierEdits>,
) -> Option<EarlierWork> {
    let turns = shown.turns.as_slice();
    let is_known = known.map_or_else(|| holds_whole_chat(shown), |known| known.fits(turns));
    let place = turns.iter().position(|shown| shown.id == *turn);
    let older = &turns[place.filter(|_| is_known)? + 1..];
    let (_, files) = chat_edited_files_for_filter(older, ChatTurnFilter::AllTurns, &[], known);
    let mut work = EarlierWork {
        files: files.into_iter().map(|file| file.change).collect(),
        ..EarlierWork::default()
    };
    for turn in older {
        work.add_subagents(turn.items.as_slice());
    }
    let known = known.into_iter().flat_map(EarlierEdits::subagents);
    add_older_subagents(&mut work.subagents, known);
    Some(work)
}

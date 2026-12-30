use gpui::{AppContext as _, Context, Task};
use sage_acp_protocol::contract::SageTurnId;
use sage_acp_store::{AcpChatPage, RecordedChildState};
use sage_core::error::AppResult;
use sage_host_runtime::edited_files::EarlierWork;
use sage_ui_model::{TranscriptSubagent, add_older_subagents};

use super::WorkbenchState;
use super::changes::{ChatTurnFilter, EarlierEdits, EditedFiles, chat_edited_files_for_filter};
use crate::runtime::BackendRuntime;

pub(super) struct CachedOldestTurn {
    turn_id: SageTurnId,
    work: EarlierWork,
    child_states: Vec<RecordedChildState>,
}

pub(super) type OldestTurnRead = (EarlierWork, Vec<RecordedChildState>);

impl WorkbenchState {
    pub(super) fn keep_earlier_edits(
        &mut self,
        chat_id: &str,
        page: &AcpChatPage,
        (in_oldest_turn, oldest_child_states): OldestTurnRead,
        cx: &mut Context<Self>,
    ) -> bool {
        let known = self.async_refresh.earlier_edits.remove(chat_id);
        let oldest_turn = match page.turns.as_slice().last() {
            Some(oldest) if !holds_whole_chat(page) => oldest.id.clone(),
            _ => return known.is_some(),
        };
        let shown = self.chat_pages.get(chat_id).map(|chat| chat.page.as_ref());
        let newest = |page: &AcpChatPage| page.turns.as_slice().first().map(|turn| turn.id.clone());
        let has_new_turn = shown.and_then(newest) != newest(page);
        let known = known.filter(|known| !(has_new_turn && known.has_failed()));
        let is_remote = self.active_host_id().is_remote();
        let changed = match known.as_ref() {
            Some(prev) if prev.oldest_turn == oldest_turn => {
                !is_remote
                    && (prev.in_oldest_turn.files != in_oldest_turn.files
                        || prev.in_oldest_turn.subagents != in_oldest_turn.subagents)
            }
            _ => false,
        };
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
            oldest_child_states,
            before_page,
            count,
        };
        let edits = &mut self.async_refresh.earlier_edits;
        edits.insert(chat_id.to_owned(), earlier);
        changed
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
        let Some(oldest) = page.turns.as_slice().last() else {
            return Task::ready(());
        };
        let (host_id, runtime) = (self.active_host_id(), self.runtime.clone());
        let (project, chat, oldest_id) = (
            page.project_id.clone(),
            page.chat_id.clone(),
            oldest.id.clone(),
        );
        cx.spawn(async move |this, cx| {
            let chat_id = chat.as_str().to_owned();
            let read = cx.background_spawn(async move {
                if host_id.is_remote() {
                    return runtime.remote_earlier_edits(host_id, &project, &chat, &oldest_id);
                }
                let before = runtime.engine().edits_before(&project, &chat, &oldest_id)?;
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

impl WorkbenchState {
    pub(super) fn cached_oldest_turn_edits(&self, chat_id: &str) -> Option<CachedOldestTurn> {
        let earlier = self.async_refresh.earlier_edits.get(chat_id)?;
        let prev_oldest = self.chat_pages.get(chat_id)?.page.turns.as_slice().last()?;
        let all_settled = earlier
            .in_oldest_turn
            .subagents
            .iter()
            .all(|subagent| !subagent.state.is_active());
        (prev_oldest.terminal_at.is_some() && prev_oldest.id == earlier.oldest_turn && all_settled)
            .then(|| CachedOldestTurn {
                turn_id: earlier.oldest_turn.clone(),
                work: earlier.in_oldest_turn.clone(),
                child_states: earlier.oldest_child_states.clone(),
            })
    }
}

pub(super) fn fetch_measured_page_with_oldest_edits(
    runtime: &BackendRuntime,
    host_id: sage_host_protocol::id::HostId,
    project_id: &str,
    chat_id: &str,
    prev: Option<(
        std::sync::Arc<AcpChatPage>,
        std::sync::Arc<sage_acp_store::PageSizeCache>,
    )>,
    cached_oldest: Option<CachedOldestTurn>,
) -> AppResult<(sage_acp_store::MeasuredChatPage, AppResult<OldestTurnRead>)> {
    let measured = runtime.refresh_chat_page_measured_for_host(
        host_id,
        project_id,
        chat_id,
        prev.as_ref().map(|(p, s)| (p.as_ref(), s.as_ref())),
    )?;
    let in_oldest = edits_in_oldest_turn(runtime, &measured.page, cached_oldest);
    Ok((measured, in_oldest))
}

pub(super) fn edits_in_oldest_turn(
    runtime: &BackendRuntime,
    page: &AcpChatPage,
    cached: Option<CachedOldestTurn>,
) -> AppResult<OldestTurnRead> {
    match page.turns.as_slice().last() {
        Some(oldest) if !holds_whole_chat(page) => {
            if let Some(cached) = cached
                && oldest.id == cached.turn_id
                && oldest.terminal_at.is_some()
            {
                if cached.work.subagents.is_empty() {
                    return Ok((cached.work, cached.child_states));
                }
                if let Ok(states) = runtime.engine().child_states_in_turn(
                    &page.project_id,
                    &page.chat_id,
                    &oldest.session_id,
                    oldest.runtime_epoch,
                    &oldest.id,
                ) && states == cached.child_states
                {
                    return Ok((cached.work, states));
                }
            }
            let child_states = runtime.engine().child_states_in_turn(
                &page.project_id,
                &page.chat_id,
                &oldest.session_id,
                oldest.runtime_epoch,
                &oldest.id,
            )?;
            let work = runtime
                .engine()
                .edits_in_turn(&page.project_id, &oldest.id)?;
            Ok((work, child_states))
        }
        _ => Ok((EarlierWork::default(), Vec::new())),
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

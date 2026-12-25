use gpui::{AppContext as _, Context, Task};
use sage_acp_protocol::contract::SageTurnId;
use sage_acp_store::{
    AcpChatPage, StoreError, TurnProjection, load_oldest_turn_edits, visit_edits_before,
};
use sage_db::database::Database;
use sage_domain::repository::FileChange;

use super::WorkbenchState;
use super::changes::{ChatTurnFilter, EditedFiles, chat_edited_files_for_filter};

pub(crate) struct EarlierEdits {
    oldest_turn: SageTurnId,
    in_oldest_turn: Vec<FileChange>,
    before_page: Vec<FileChange>,
    count: Option<Task<()>>,
}

impl EarlierEdits {
    pub(super) fn files(&self) -> impl Iterator<Item = &FileChange> {
        self.in_oldest_turn.iter().chain(&self.before_page)
    }

    pub(super) fn fits(&self, turns: &[TurnProjection]) -> bool {
        turns.last().is_some_and(|turn| turn.id == self.oldest_turn)
    }
}

impl WorkbenchState {
    pub fn is_counting_edits(&self, chat_id: &str) -> bool {
        self.chat_pages.get(chat_id).is_some_and(|chat| {
            let earlier = self.async_refresh.earlier_edits.get(chat_id);
            !holds_whole_chat(&chat.page)
                && !earlier.is_some_and(|earlier| {
                    earlier.count.is_none() && earlier.fits(chat.page.turns.as_slice())
                })
        })
    }

    pub(super) fn keep_earlier_edits(
        &mut self,
        chat_id: &str,
        page: &AcpChatPage,
        in_oldest_turn: Vec<FileChange>,
        cx: &mut Context<Self>,
    ) {
        let known = self.async_refresh.earlier_edits.remove(chat_id);
        let oldest_turn = match page.turns.as_slice().last() {
            Some(oldest) if !holds_whole_chat(page) => oldest.id.clone(),
            _ => return,
        };
        let shown = self.chat_pages.get(chat_id).map(|chat| &chat.page);
        let (before_page, count) = match known {
            Some(known) if known.oldest_turn == oldest_turn => (known.before_page, known.count),
            known => {
                match shown.and_then(|shown| edits_before(&oldest_turn, shown, known.as_ref())) {
                    Some(files) => (files, known.and_then(|known| known.count)),
                    None => (Vec::new(), Some(self.count_edits_before(page, cx))),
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

    fn count_edits_before(&self, page: &AcpChatPage, cx: &mut Context<Self>) -> Task<()> {
        let (runtime, page) = (self.runtime.clone(), page.clone());
        cx.spawn(async move |this, cx| {
            let chat_id = page.chat_id.as_str().to_owned();
            let read = cx
                .background_spawn(async move {
                    let mut edited = EditedFiles::default();
                    visit_edits_before(runtime.database(), &page, |items| edited.add_turn(items))?;
                    Ok::<_, StoreError>(edited.into_changes())
                })
                .await;
            let _ = this.update(cx, |s, cx| match read {
                Ok(files) => {
                    let Some(earlier) = s.async_refresh.earlier_edits.get_mut(&chat_id) else {
                        return;
                    };
                    let mut edited = EditedFiles::default();
                    edited.add_files(earlier.before_page.iter().chain(&files), &[]);
                    earlier.before_page = edited.into_changes();
                    earlier.count = None;
                    s.sync_editor_review_for_chat(&chat_id, false);
                    cx.notify();
                }
                Err(error) => {
                    tracing::warn!(%error, "earlier edits of a chat were not read");
                    s.async_refresh.earlier_edits.remove(&chat_id);
                }
            });
        })
    }
}

fn holds_whole_chat(page: &AcpChatPage) -> bool {
    page.next_cursor.is_none() && page.forked_from.is_none()
}

pub(super) fn edits_in_oldest_turn(
    database: &Database,
    page: &AcpChatPage,
) -> Result<Vec<FileChange>, StoreError> {
    if holds_whole_chat(page) {
        return Ok(Vec::new());
    }
    let mut edited = EditedFiles::default();
    edited.add_turn(&load_oldest_turn_edits(database, page)?);
    Ok(edited.into_changes())
}

fn edits_before(
    turn: &SageTurnId,
    shown: &AcpChatPage,
    known: Option<&EarlierEdits>,
) -> Option<Vec<FileChange>> {
    let turns = shown.turns.as_slice();
    let is_known = known.map_or_else(|| holds_whole_chat(shown), |known| known.fits(turns));
    let place = turns.iter().position(|shown| shown.id == *turn);
    let older = &turns[place.filter(|_| is_known)? + 1..];
    let (_, files) = chat_edited_files_for_filter(older, ChatTurnFilter::AllTurns, &[], known);
    Some(files.into_iter().map(|file| file.change).collect())
}

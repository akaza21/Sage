use std::sync::Arc;

use sage_acp_protocol::contract::SageTurnId;
use sage_acp_store::{
    AcpChatPage, StoreError, TurnProjection, load_oldest_turn_edits, visit_edits_before,
};
use sage_db::database::Database;
use sage_domain::repository::FileChange;

use super::changes::{EditedFiles, edited_files_in_turns};

#[derive(Debug, Clone)]
pub(crate) struct EarlierEdits {
    oldest_turn: Option<SageTurnId>,
    in_oldest_turn: Vec<FileChange>,
    before_page: Arc<[FileChange]>,
}

impl EarlierEdits {
    pub(super) fn load(
        database: &Database,
        page: &AcpChatPage,
        known: Option<Self>,
    ) -> Result<Self, StoreError> {
        let in_oldest_turn = load_oldest_turn_edits(database, page)?;
        let before_page = match known.filter(|known| known.fits(page.turns.as_slice())) {
            Some(known) => known.before_page,
            None => {
                let mut edited = EditedFiles::default();
                visit_edits_before(database, page, |items| edited.add_turn(items))?;
                edited.into_changes().into()
            }
        };
        Ok(Self {
            oldest_turn: page.turns.as_slice().last().map(|turn| turn.id.clone()),
            in_oldest_turn: edited_files_in_turns([in_oldest_turn.as_slice()]),
            before_page,
        })
    }

    pub(super) fn files(&self) -> impl Iterator<Item = &FileChange> {
        self.in_oldest_turn.iter().chain(&*self.before_page)
    }

    pub(super) fn fits(&self, turns: &[TurnProjection]) -> bool {
        self.oldest_turn.as_ref() == turns.last().map(|turn| &turn.id)
    }
}

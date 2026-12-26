use sage_core::encoded_len::encoded_len;

use super::{page_bytes::PAGE_BYTES, *};

impl AcpService {
    pub(super) fn compose_session_surface(&self, page: &mut AcpChatPage) -> Result<(), StoreError> {
        let Some(session) = page.current_session() else {
            return Ok(());
        };
        let latest_only = session.capabilities.rewind.targets
            == sage_acp_protocol::intent::RewindTargets::LatestTurn;
        let mut view = sage_acp_store::session_chat_view(
            &self.database,
            page.project_id.as_str(),
            page.chat_id.as_str(),
            session.id.as_str(),
            session.runtime_epoch.map(|epoch| epoch.get()),
        )?
        .unwrap_or_default();
        let latest = page
            .turns
            .as_slice()
            .iter()
            .max_by_key(|turn| (turn.created_at, turn.ordinal))
            .filter(|turn| turn.session_id == session.id && turn.terminal_at.is_some());
        let undo = latest
            .zip(page.current_owner())
            .map(|(turn, owner)| {
                let undo = self.turn_undo(&owner, &session.capabilities, turn.id.as_str())?;
                Ok::<_, StoreError>(undo.map(|undo| (turn.id.clone(), undo.keeps_files)))
            })
            .transpose()?
            .flatten();
        view.undo_keeps_files = undo.as_ref().is_some_and(|(_, keeps)| *keeps);
        view.undo_previews_files =
            undo.is_some() && super::file_rewind::offers_file_rewind(session.capabilities.rewind);
        view.undo_turn = undo.map(|(turn, _)| turn);
        let undo_turn = view.undo_turn.clone().filter(|_| latest_only);
        page.session_surface = (view != Default::default()).then_some(view);
        let bytes =
            encoded_len(page).map_err(|_| StoreError::Corrupt("chat page serialization"))?;
        if bytes > PAGE_BYTES {
            page.session_surface = None;
            return Ok(());
        }
        let mut turns = page.turns.as_mut_slice().iter_mut();
        if let Some(turn) = undo_turn.and_then(|id| turns.find(|turn| turn.id == id)) {
            turn.conversation_target = true;
        }
        Ok(())
    }
}

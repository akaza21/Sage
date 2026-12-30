use super::*;

impl AcpService {
    pub(super) fn compose_session_surface(
        &self,
        measured: &mut sage_acp_store::MeasuredChatPage,
        size: &PageBytes,
    ) -> Result<(), StoreError> {
        let page = &mut measured.page;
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
        let undo = match (latest, page.current_owner()) {
            (Some(turn), Some(owner)) => self
                .turn_undo(&owner, &session.capabilities, turn.id.as_str())?
                .map(|undo| (turn.id.clone(), undo.keeps_files)),
            _ => None,
        };
        view.undo_keeps_files = undo.as_ref().is_some_and(|(_, keeps)| *keeps);
        view.undo_previews_files =
            undo.is_some() && super::file_rewind::offers_file_rewind(session.capabilities.rewind);
        view.undo_turn = undo.as_ref().map(|(turn, _)| turn.clone());
        page.session_surface = (view != Default::default()).then_some(view);
        if page.session_surface.is_some()
            && size.of(page)? > sage_core::limits::LIMITS.durable.history_page_bytes as usize
        {
            page.session_surface = None;
        } else if page.session_surface.is_some()
            && latest_only
            && let Some((id, _)) = undo
            && let Some((idx, turn)) = page
                .turns
                .as_mut_slice()
                .iter_mut()
                .enumerate()
                .find(|(_, turn)| turn.id == id)
            && !turn.conversation_target
        {
            turn.conversation_target = true;
            // `"true".len() - "false".len() == -1`
            if let Some(bytes) = measured.sizes.turn_bytes.get_mut(idx) {
                *bytes = bytes.saturating_sub(1);
                measured.sizes.turns_bytes = measured.sizes.turns_bytes.saturating_sub(1);
            }
        }
        Ok(())
    }
}

use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SageAgentSessionId, SageItemId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState, TurnState};
use sage_acp_store::{AcpChatPage, ItemContent, ItemOrigin, ItemProjection, TurnProjection};
use sage_gpui::state::LoadedChat;
use sage_ui_model::ChatViewModelCache;

pub(crate) fn turn(
    page: &AcpChatPage,
    ordinal: u64,
    state: TurnState,
    contents: Vec<(Option<ToolState>, ItemContent)>,
) -> TurnProjection {
    let id = SageTurnId::parse(format!("turn-{ordinal}")).unwrap();
    let session_id = SageAgentSessionId::parse("session").unwrap();
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let revision = EntityRevision::new(1).unwrap();
    let item = |(index, (tool_state, content)): (usize, _)| ItemProjection {
        id: SageItemId::parse(format!("item-{ordinal}-{index}")).unwrap(),
        project_id: page.project_id.clone(),
        chat_id: page.chat_id.clone(),
        session_id: session_id.clone(),
        turn_id: id.clone(),
        runtime_epoch,
        ordinal: index as u64 + 1,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        tool_state,
        revision,
        created_at: 1_000,
        updated_at: 4_000,
        terminal_at: Some(4_000),
        content,
    };
    let items = contents.into_iter().enumerate().map(item).collect();
    TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        access_mode: None,
        id,
        session_id,
        runtime_epoch,
        ordinal,
        state,
        revision,
        created_at: 1_000,
        updated_at: 4_000,
        terminal_at: (state != TurnState::Running).then_some(4_000),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::default(),
        browser_operations: BoundedVec::default(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    }
}

pub(crate) fn loaded(mut page: AcpChatPage, turns: Vec<TurnProjection>) -> LoadedChat {
    page.turns = BoundedVec::new("turns", turns).unwrap();
    let mut cache = ChatViewModelCache::new();
    let view = cache.apply_page(&page).clone();
    LoadedChat { page, cache, view }
}

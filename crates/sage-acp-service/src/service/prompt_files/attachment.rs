use super::FileStages;

pub fn release_detached(
    stages: &std::sync::Mutex<FileStages>,
    database: &sage_db::database::Database,
) {
    let owners = stages
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .owners();
    if owners.is_empty() {
        return;
    }
    let ended: Vec<_> = owners
        .into_iter()
        .filter(|(project, chat, attached_at)| {
            attachment(database, project, chat).is_ok_and(|live| live != Some(*attached_at))
        })
        .collect();
    let mut stages = stages
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (project, chat, attached_at) in ended {
        let key = (project, chat);
        if stages
            .batches
            .get(&key)
            .is_some_and(|b| b.attached_at == attached_at)
        {
            stages.batches.remove(&key);
        }
        if stages
            .sent
            .get(&key)
            .is_some_and(|s| s.attached_at == attached_at)
        {
            stages.sent.remove(&key);
        }
    }
}

pub fn retry_origin(
    database: &sage_db::database::Database,
    project: &str,
    chat: &str,
    turn: &str,
) -> Result<Option<super::RetryOrigin>, sage_acp_store::store::StoreError> {
    let row = sage_acp_store::store::service_queries::retry_origin_row(
        &database.connection(),
        project,
        chat,
        turn,
    )?;
    Ok(row.map(|(client_intent_id, payload)| super::RetryOrigin {
        client_intent_id,
        attachments: payload.as_deref().and_then(attachment_count),
    }))
}

fn attachment_count(payload: &str) -> Option<usize> {
    let value = serde_json::from_str::<serde_json::Value>(payload).ok()?;
    let payload = value.get("payload").unwrap_or(&value);
    let Some(count) = payload.get("attachments") else {
        return Some(0);
    };
    usize::try_from(count.as_u64()?).ok()
}

pub fn attachment(
    database: &sage_db::database::Database,
    project: &str,
    chat: &str,
) -> sage_core::error::AppResult<Option<i64>> {
    sage_workbench_store::chat_queries::chat_tab_attached_at(database, project, chat)
}

use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::contract::RequiredText;

use super::super::{
    CodexAdapter, IngressDisposition, IngressError, record_unprojected,
    support::{identity, text},
};

pub(super) fn thread_settings_updated(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Ok(thread) = text(params, "threadId", 512) else {
        record_unprojected("thread/settings/updated");
        return Ok(IngressDisposition::IgnoredLate);
    };
    adapter.expect_thread(thread).map_err(identity)?;
    let Some(settings) = params.object("threadSettings") else {
        record_unprojected("thread/settings/updated");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let Some(model) = text(settings, "model", 512)
        .ok()
        .and_then(|value| RequiredText::new("model", value).ok())
    else {
        record_unprojected("thread/settings/updated");
        return Ok(IngressDisposition::IgnoredLate);
    };
    let effort = match settings.get("effort") {
        None | Some(Value::Null) => None,
        Some(_) => match text(settings, "effort", 512)
            .ok()
            .and_then(|value| RequiredText::new("reasoningEffort", value).ok())
        {
            Some(effort) => Some(effort),
            None => {
                record_unprojected("thread/settings/updated");
                None
            }
        },
    };
    Ok(IngressDisposition::SettingsUpdated { model, effort })
}

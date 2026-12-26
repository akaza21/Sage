use sage_acp_core::MessageFields;
use serde_json::{Map, Value};

use sage_acp_protocol::contract::RequiredText;

use super::super::{
    CodexAdapter, IngressDisposition, IngressError, record_unprojected, support::text, unprojected,
};

const METHOD: &str = "thread/settings/updated";

pub(super) fn thread_settings_updated(
    adapter: &CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Ok(thread) = text(params, "threadId", 512) else {
        return unprojected(METHOD);
    };
    adapter.expect_thread(thread)?;
    let settings = params.object("threadSettings");
    let named = |key| RequiredText::new(key, text(settings?, key, 512).ok()?).ok();
    let Some(model) = named("model") else {
        return unprojected(METHOD);
    };
    let effort = named("effort");
    if effort.is_none()
        && settings
            .and_then(|settings| settings.get("effort"))
            .is_some_and(|effort| !effort.is_null())
    {
        record_unprojected(METHOD);
    }
    Ok(IngressDisposition::SettingsUpdated { model, effort })
}

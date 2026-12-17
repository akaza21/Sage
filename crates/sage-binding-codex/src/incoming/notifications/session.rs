use serde_json::{Map, Value};

use super::super::{
    CodexAdapter, IngressDisposition, IngressError, record_unprojected,
    support::{identity, text},
};

pub(super) fn thread_name_updated(
    adapter: &mut CodexAdapter,
    params: &Map<String, Value>,
) -> Result<IngressDisposition, IngressError> {
    let Ok(thread) = text(params, "threadId", 512) else {
        record_unprojected("thread/name/updated");
        return Ok(IngressDisposition::IgnoredLate);
    };
    if adapter.has_bound_thread() {
        adapter.expect_thread(thread).map_err(identity)?;
    }
    let name = match params.get("threadName") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.as_str()),
        Some(_) => {
            record_unprojected("thread/name/updated");
            return Ok(IngressDisposition::IgnoredLate);
        }
    };
    if !adapter.has_bound_thread() {
        return Ok(IngressDisposition::IgnoredLate);
    }
    let _ = (adapter.thread_session_id(thread).map_err(identity)?, name);
    // W56-P3-7: Sage owns chat titles from the first user message via one shared TitleScheduler;
    // ignore unsolicited harness thread-name pushes so Codex never overwrites Sage's title.
    Ok(IngressDisposition::IgnoredLate)
}

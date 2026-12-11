use serde_json::{Map, Value};

use sage_acp_core::harness_title_event;

use super::super::{
    CodexAdapter, IncomingEvent, IngressDisposition, IngressError, record_unprojected,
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
    let id = adapter.thread_session_id(thread).map_err(identity)?;
    Ok(match name.and_then(harness_title_event) {
        Some(event) => IngressDisposition::Events(vec![IncomingEvent::Session { id, event }]),
        None => IngressDisposition::IgnoredLate,
    })
}

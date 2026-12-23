use serde_json::Value;

use sage_acp_core::ScopePolicy;

pub struct CodexScope;

impl ScopePolicy for CodexScope {
    fn thread_of<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        let params = frame.get("params")?;
        params
            .get("threadId")
            .or_else(|| params.get("thread").and_then(|thread| thread.get("id")))
            .and_then(Value::as_str)
    }

    fn opens_thread(&self, method: &str) -> bool {
        matches!(method, "thread/start" | "thread/resume" | "thread/fork")
    }

    fn thread_in_result<'a>(&self, result: &'a Value) -> Option<&'a str> {
        result.get("thread")?.get("id")?.as_str()
    }

    fn child_announced<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        if !matches!(
            frame.get("method").and_then(Value::as_str),
            Some("item/started" | "item/completed")
        ) {
            return None;
        }
        let item = frame.get("params")?.get("item")?;
        match item.get("type")?.as_str()? {
            "subAgentActivity" => item.get("agentThreadId")?.as_str(),
            "collabAgentToolCall" if item.get("tool")? == "spawnAgent" => {
                item.pointer("/receiverThreadIds/0")?.as_str()
            }
            _ => None,
        }
    }

    fn request_resolved<'a>(&self, frame: &'a Value) -> Option<&'a Value> {
        if frame.get("method").and_then(Value::as_str) != Some("serverRequest/resolved") {
            return None;
        }
        frame.get("params")?.get("requestId")
    }

    fn thread_released<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        if !matches!(
            frame.get("method").and_then(Value::as_str),
            Some("thread/unsubscribe" | "thread/archive")
        ) {
            return None;
        }
        frame.get("params")?.get("threadId")?.as_str()
    }

    fn thread_closed<'a>(&self, frame: &'a Value) -> Option<&'a str> {
        if frame.get("method").and_then(Value::as_str) != Some("thread/closed") {
            return None;
        }
        frame.get("params")?.get("threadId")?.as_str()
    }

    fn is_handshake_request(&self, method: &str) -> bool {
        method == "initialize"
    }

    fn is_handshake_notification(&self, method: &str) -> bool {
        method == "initialized"
    }
}

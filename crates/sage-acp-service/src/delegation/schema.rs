use serde_json::{Value, json};

pub fn agents_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_list_harnesses",
            "description": "Inspect caller limits, admitted harnesses, models, and capabilities.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_spawn_subthread",
            "description": "Spawn a durable child sub-agent on an admitted harness. Completion wakes this chat automatically.",
            "inputSchema": {
                "type": "object",
                "required": ["title", "prompt"],
                "additionalProperties": false,
                "properties": {
                    "clientRequestId": { "type": "string", "pattern": "^[A-Za-z0-9._:-]{1,128}$" },
                    "title": { "type": "string", "minLength": 1, "maxLength": 120 },
                    "prompt": { "type": "string", "minLength": 1, "maxLength": 16384 },
                    "role": {
                        "type": "string",
                        "enum": ["implementation", "research", "review", "design", "test", "general"]
                    },
                    "harnessId": { "type": "string" },
                    "modelId": { "type": "string" },
                    "effort": { "type": "string" },
                    "accessMode": {
                        "type": "string",
                        "enum": ["readOnly", "plan", "ask", "acceptEdits", "workspaceWrite", "auto"]
                    },
                    "workspaceMode": {
                        "type": "string",
                        "enum": ["readOnly", "shared", "worktree"]
                    },
                    "wake": { "type": "string", "enum": ["always", "never"] }
                }
            }
        }),
        json!({
            "name": "sage_wait_subthread",
            "description": "Block up to 30s until child sub-agents settle or need attention. Prefer automatic completion wakes over waiting.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "subthreadIds": { "type": "array", "items": { "type": "string" } },
                    "waitFor": { "type": "string", "enum": ["any", "all"] },
                    "until": { "type": "string", "enum": ["settled", "attention"] },
                    "timeoutSecs": { "type": "integer", "minimum": 1, "maximum": 30 }
                }
            }
        }),
        json!({
            "name": "sage_read_subthread",
            "description": "Read bounded answer, paged events, changed files, and artifacts of an owned sub-agent.",
            "inputSchema": {
                "type": "object",
                "required": ["subthreadId"],
                "additionalProperties": false,
                "properties": {
                    "subthreadId": { "type": "string" },
                    "cursor": { "type": ["string", "null"] },
                    "maxBytes": { "type": "integer", "minimum": 1024, "maximum": 32768 },
                    "include": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["answer", "events", "files", "artifacts"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "sage_message_subthread",
            "description": "Send a follow-up prompt to an owned sub-agent via auto, steer, or queue delivery.",
            "inputSchema": {
                "type": "object",
                "required": ["subthreadId", "prompt"],
                "additionalProperties": false,
                "properties": {
                    "clientRequestId": { "type": "string", "pattern": "^[A-Za-z0-9._:-]{1,128}$" },
                    "subthreadId": { "type": "string" },
                    "prompt": { "type": "string", "minLength": 1, "maxLength": 16384 },
                    "delivery": { "type": "string", "enum": ["auto", "steer", "queue"] }
                }
            }
        }),
        json!({
            "name": "sage_cancel_subthread",
            "description": "Cancel an active owned sub-agent (and descendants by default).",
            "inputSchema": {
                "type": "object",
                "required": ["subthreadId"],
                "additionalProperties": false,
                "properties": {
                    "clientRequestId": { "type": "string", "pattern": "^[A-Za-z0-9._:-]{1,128}$" },
                    "subthreadId": { "type": "string" },
                    "cascade": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "sage_list_subthreads",
            "description": "List child sub-agents owned by this chat.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "filter": { "type": "string", "enum": ["active", "all"] }
                }
            }
        }),
    ]
}

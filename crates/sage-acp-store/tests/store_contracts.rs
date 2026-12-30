use std::{path::Path, time::Duration};

use rusqlite::{
    Connection,
    hooks::{AuthAction, AuthContext, Authorization},
};
use sage_acp_core::test_support::capabilities_json_with;
use sage_acp_protocol::{
    contract::{
        RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
        SageTurnId,
    },
    intent::{ExternalId, NormalizedPayload, RewindTargets},
    lifecycle::{ItemLifecycle, ServerRequestState, ToolState, TurnState},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    AdapterStoreOwner, ChildTranscriptScope, ItemContent, ItemIngressCommand, RequestStateCommand,
    StoreError, TitleClaim, TurnUndoneCommand, apply_harness_title_in, apply_item_ingress,
    apply_request_state, claim_title_attempt, fork_lineage_for_child, fork_source, hex_digest,
    insert_chat_records, insert_project_row, install_fork, load_chat_page, load_chat_page_measured,
    load_fork_history, load_sent_messages, load_snapshot, load_thread, open_migrated_database,
    persist_turn_status_in, rebind_fork_external_session, record_native_turn, record_turn_undone,
    refresh_chat_page_measured, resolve_fork_lineage_chat, runs_background_work,
    seed_empty_project,
};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};
use sage_test_support::temp_dir::TestTempDir;
use serde_json::{Value, json};

fn project() -> SageProjectId {
    SageProjectId::parse("project").unwrap()
}

fn chat() -> SageChatId {
    SageChatId::parse("chat").unwrap()
}

fn session() -> SageAgentSessionId {
    SageAgentSessionId::parse("session").unwrap()
}

fn turn(id: &str) -> SageTurnId {
    SageTurnId::parse(id).unwrap()
}

fn epoch() -> RuntimeEpoch {
    RuntimeEpoch::new(1).unwrap()
}

fn external(id: &str) -> ExternalId {
    ExternalId::new("external", id).unwrap()
}

fn runtime() -> RuntimeOwner {
    RuntimeOwner {
        project_id: project(),
        chat_id: chat(),
        session_id: session(),
        runtime_epoch: epoch(),
    }
}

fn owner(turn_id: &str) -> AdapterStoreOwner {
    AdapterStoreOwner {
        owner: runtime(),
        turn_id: turn(turn_id),
        binding_digest: "a".repeat(64),
        external_session_id: external("native-session"),
    }
}

/// A chat whose session is running its first turn.
fn running_chat() -> Database {
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    let db = open_migrated_database(Path::new(":memory:"), options).unwrap();
    {
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        insert_project_row(&transaction, "project", "Sage", 1).unwrap();
        seed_empty_project(&transaction, "project", None, 1).unwrap();
        insert_chat_records(&transaction, "project", "chat", "Chat: New chat", "{}", 1).unwrap();
        let capabilities = capabilities_json_with(|capabilities| {
            capabilities.rewind.fork_at = true;
            capabilities.rewind.targets = RewindTargets::AnyUserMessage;
        });
        let digest = "a".repeat(64);
        transaction
            .execute_batch(&format!(
                "INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal)
                 VALUES('root','project','D:\\repo','d:/repo',0);
                 UPDATE chats SET projection_revision=1;
                 INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
                 VALUES('session','project','chat',0,'codex-app-server','{digest}','native-session','{capabilities}','active','hot',1,1);
                 INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
                 VALUES('project','chat','session',1,1);
                 INSERT INTO acp_session_usage VALUES('project','chat','session',1,0,0,0,0,0,1);
                 INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
                 VALUES('project','chat','session',1,'running','{digest}',1);"
            ))
            .unwrap();
        add_turn(&transaction, "turn-1", 0);
        transaction.commit().unwrap();
    }
    db
}

fn add_turn(connection: &Connection, id: &str, ordinal: i64) {
    connection
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at)
             VALUES(?1,'project','chat','session',1,?2,?1,'running','correlated',5,5)",
            (id, ordinal),
        )
        .unwrap();
}

/// Ends the running turn, which the harness knows as `native_id`.
fn end_turn(db: &Database, id: &str, native_id: &str) {
    let mut connection = db.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    record_native_turn(&transaction, &owner(id), &external(native_id), 500).unwrap();
    transaction
        .execute(
            "UPDATE turns SET state='completed',terminal_at=500 WHERE id=?1",
            [id],
        )
        .unwrap();
    transaction.commit().unwrap();
}

fn add_item(connection: &mut Connection, id: &str, tool_state: Option<ToolState>, payload: Value) {
    let payload: NormalizedPayload = serde_json::from_value(payload).unwrap();
    let live = tool_state.is_some_and(|state| !state.is_terminal());
    let owner = owner("turn-1");
    let command = ItemIngressCommand {
        owner: owner.owner,
        turn_id: owner.turn_id,
        external_item_id: external(id),
        activity_id: None,
        lifecycle: if live {
            ItemLifecycle::Streaming
        } else {
            ItemLifecycle::Completed
        },
        tool_state,
        payload_digest: hex_digest(&serde_json::to_vec(&payload).unwrap()),
        payload,
        encoded_payload: None,
        now_millis: 10,
    };
    apply_item_ingress(connection, command).unwrap();
}

fn text(body: &str) -> Value {
    json!({"kind": "text", "payload": {"text": body}})
}

/// Every field of `expected` is in `shown`. A null field must be absent.
fn assert_shows(shown: &Value, expected: &Value, case: &str) {
    match expected.as_object() {
        Some(fields) => {
            for (name, value) in fields {
                assert_shows(&shown[name], value, &format!("{case}.{name}"));
            }
        }
        None => assert_eq!(shown, expected, "{case}"),
    }
}

/// Stores each payload and checks what the reloaded chat shows for it.
fn assert_projects(rows: Vec<(&str, Option<ToolState>, Value, Value)>) {
    let db = running_chat();
    let mut connection = db.write_connection().unwrap();
    for (id, tool_state, payload, _) in &rows {
        add_item(&mut connection, id, *tool_state, payload.clone());
    }
    let page = load_chat_page(&connection, project(), chat(), None).unwrap();
    let items = page.turns.as_slice()[0].items.as_slice();
    assert_eq!(items.len(), rows.len());
    for (item, (id, _, _, expected)) in items.iter().zip(rows) {
        let content = serde_json::to_value(&item.content).unwrap();
        let shown = match &item.content {
            ItemContent::ToolCall { .. } => &content["payload"]["presentation"],
            _ => &content["payload"],
        };
        assert_shows(shown, &expected, id);
    }
}

fn tool(category: &str, label: &str, execution: Value) -> Value {
    json!({
        "kind": "toolCall",
        "payload": {
            "category": category,
            "label": label,
            "locations": [resource("src/main.rs")],
            "execution": execution,
        },
    })
}

fn resource(path: &str) -> Value {
    json!({"kind": "resource", "resource": {"rootId": "root", "relativePath": path}})
}

fn diff(additions: u64, deletions: u64) -> Value {
    json!({
        "kind": "fileChangeDiff",
        "payload": {
            "resource": resource("src/main.rs"),
            "summary": "Updated",
            "additions": additions,
            "deletions": deletions,
            "operation": "updated",
            "truncated": false,
        },
    })
}

#[test]
fn a_harness_title_is_written_once_and_never_over_the_users() {
    let db = running_chat();
    let mut connection = db.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    insert_chat_records(&transaction, "project", "renamed", "Chat: Mine", "{}", 1).unwrap();
    transaction
        .execute(
            "UPDATE chats SET title_source='user' WHERE id='renamed'",
            [],
        )
        .unwrap();
    for (id, title) in [("chat", "First"), ("chat", "Second"), ("renamed", "Third")] {
        apply_harness_title_in(&transaction, "project", id, title, 10).unwrap();
    }
    let titles: String = transaction
        .query_row(
            "SELECT group_concat(title||' '||title_source,', ') FROM chats",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(titles, "Chat: First harness, Chat: Mine user");
}

#[test]
fn a_title_is_made_from_the_users_first_message_only() {
    let db = running_chat();
    {
        let mut connection = db.write_connection().unwrap();
        let prompt = text("Reply with OK").to_string();
        connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
                 VALUES('prompt','project','chat','session','turn-1',1,0,'primary','text','completed',?1,?2,?3,5,5,5)",
                (&prompt, prompt.len() as i64, hex_digest(prompt.as_bytes())),
            )
            .unwrap();
        add_item(&mut connection, "answer", None, text("I refuse"));
    }
    end_turn(&db, "turn-1", "native-1");
    let runtime = runtime();
    let claim = claim_title_attempt(&db, runtime, turn("turn-1"), true).unwrap();
    let TitleClaim::Started(attempt) = claim else {
        panic!("a new chat has no title attempt yet");
    };
    let asked = "Name the chat that starts with the message below. Do not answer it.";
    assert_eq!(attempt.input, format!("{asked}\n\nUser:\nReply with OK"));
}

fn add_child(db: &Database, child: &str) {
    let mut connection = db.write_connection().unwrap();
    let row = json!({
        "kind": "collaboration",
        "payload": {
            "label": "Reader",
            "message": null,
            "receiverLabels": [],
            "operation": "started",
            "agentKey": child,
        },
    });
    add_item(&mut connection, child, None, row);
    connection
        .execute_batch(&format!(
            "INSERT INTO acp_child_thread_owners(native_child_thread_id,project_id,chat_id,session_id,runtime_epoch,parent_thread_id,source,created_at)
             VALUES('{child}','project','chat','session',1,'native-session','codexSubAgentActivity',1);
             INSERT INTO acp_child_thread_bindings(item_id,project_id,chat_id,session_id,turn_id,runtime_epoch,native_child_thread_id,created_at)
             SELECT id,project_id,chat_id,session_id,turn_id,runtime_epoch,'{child}',1 FROM items WHERE external_item_id='{child}';",
        ))
        .unwrap();
}

#[test]
fn a_chat_with_many_subagents_forgets_the_oldest_ended_ones() {
    let db = running_chat();
    let last = 130;
    for index in 0..=last {
        let child = format!("child-{index}");
        add_child(&db, &child);
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        for state in [TurnState::Running, TurnState::Completed] {
            if index == 0 && state == TurnState::Completed {
                continue;
            }
            let (child, turn) = (external(&child), external(&format!("turn-of-{index}")));
            let reported =
                persist_turn_status_in(&transaction, &owner("turn-1"), &child, &turn, state, 10);
            assert!(reported.unwrap(), "{child:?} {state:?}");
        }
        transaction.commit().unwrap();
    }
    let kept: Vec<usize> = (0..=last)
        .filter(|index| {
            let child_thread_id = format!("child-{index}");
            let item_id = db
                .connection()
                .query_row(
                    "SELECT id FROM items WHERE external_item_id=?1",
                    [&child_thread_id],
                    |row| row.get(0),
                )
                .unwrap();
            let scope = ChildTranscriptScope {
                owner: runtime(),
                item_id,
                child_thread_id,
                parent_thread_id: "native-session".into(),
            };
            load_snapshot(&db, &scope).unwrap().is_some()
        })
        .collect();
    let expected: Vec<usize> = std::iter::once(0).chain(4..=last).collect();
    assert_eq!(kept, expected, "the first one still runs");
}

#[test]
fn a_child_that_outlives_its_turn_counts_as_work_until_it_ends() {
    let db = running_chat();
    let child = external("child");
    let report = |turn: &str, state, at| {
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        let turn = external(turn);
        let reported =
            persist_turn_status_in(&transaction, &owner("turn-1"), &child, &turn, state, at);
        assert!(reported.unwrap());
        transaction.commit().unwrap();
    };
    add_child(&db, "child");
    report("child-turn-1", TurnState::Running, 10);
    end_turn(&db, "turn-1", "native-1");
    let shown = |is_alive: bool| {
        let chats = load_thread(&db, &project(), &chat(), |_| is_alive).unwrap();
        let ItemContent::Collaboration { agent_states, .. } = &chats[0].work[0][0].content else {
            panic!("a subagent row")
        };
        agent_states.as_slice()[0].1.as_str().to_owned()
    };
    let works = || runs_background_work(&db, "project", "chat", "session").unwrap();
    let now = sage_core::time::now_millis();
    assert_eq!(shown(true), "running");
    assert_eq!(shown(false), "interrupted");
    assert!(!works(), "it has been silent for years");

    report("child-turn-1", TurnState::Completed, now);
    assert!(!works());
    assert_eq!(shown(true), "completed");
    report("child-turn-2", TurnState::Running, now);
    assert!(works());
    assert_eq!(shown(true), "running");
    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE session_runtime_epochs SET state='exited',terminal_at=?1",
            [now],
        )
        .unwrap();
    assert!(!works());
    assert_eq!(shown(true), "interrupted", "its agent has died");
}

#[test]
fn stored_rows_reload_with_everything_the_harness_reported() {
    let plan = format!("# Full Plan\n\n{}", "Step detail line.\n".repeat(48));
    let done = Some(ToolState::Completed);
    let command = json!({
        "kind": "toolCall",
        "payload": {
            "category": "execute",
            "label": "git status",
            "inputSummary": "git status",
            "outputSummary": "M src/lib.rs",
            "locations": [],
            "execution": {"exitCode": 0},
        },
    });
    assert_projects(vec![
        (
            "text",
            None,
            text("Legacy text"),
            json!({"text": "Legacy text", "phase": null}),
        ),
        (
            "commentary",
            None,
            json!({"kind": "text", "payload": {"text": "Checking", "phase": "commentary"}}),
            json!({"text": "Checking", "phase": "commentary"}),
        ),
        (
            "plan",
            None,
            json!({"kind": "plan", "payload": {"summary": plan}}),
            json!({"markdown": plan}),
        ),
        (
            "collaboration",
            None,
            json!({
                "kind": "collaboration",
                "payload": {
                    "label": "Subagent",
                    "message": "Audit",
                    "receiverLabels": ["Scout"],
                    "model": "gpt-6.3-astra",
                    "reasoningEffort": "high",
                },
            }),
            json!({"model": "gpt-6.3-astra", "reasoningEffort": "high"}),
        ),
        (
            "encrypted thought",
            None,
            json!({
                "kind": "thoughtSummary",
                "payload": {"summary": "", "durationMs": 4200, "estimatedTokens": 380},
            }),
            json!({"summary": "", "durationMs": 4200, "estimatedTokens": 380}),
        ),
        (
            "legacy error",
            None,
            json!({
                "kind": "error",
                "payload": {"code": "provider", "message": "oops", "retryable": true},
            }),
            json!({"code": "provider", "message": "oops", "reason": null}),
        ),
        (
            "sign-in error",
            None,
            json!({
                "kind": "error",
                "payload": {
                    "code": "auth_expired",
                    "message": "Expired",
                    "retryable": false,
                    "reason": {
                        "reasonKind": "authExpired",
                        "harnessDisplayName": "Pi",
                        "provider": "Anthropic",
                    },
                },
            }),
            json!({"reason": {"harnessDisplayName": "Pi", "provider": "Anthropic"}}),
        ),
        (
            "legacy command",
            done,
            command,
            json!({"kind": "execute", "displayCommand": null, "exitCode": 0}),
        ),
        (
            "command",
            done,
            tool(
                "execute",
                "powershell",
                json!({"detail": {"detailKind": "execute", "displayCommand": "git status"}}),
            ),
            json!({"kind": "execute", "displayCommand": "git status"}),
        ),
        (
            "detail of a newer app",
            done,
            tool(
                "read",
                "Read",
                json!({"detail": {"detailKind": "futureKind", "extra": 42}}),
            ),
            json!({"kind": "read", "lineStart": null}),
        ),
        (
            "read",
            done,
            tool(
                "read",
                "Read",
                json!({"detail": {"detailKind": "read", "lineStart": 10, "lineEnd": 42}}),
            ),
            json!({"kind": "read", "lineStart": 10, "lineEnd": 42}),
        ),
        (
            "create",
            done,
            tool(
                "create",
                "Created",
                json!({
                    "detail": {
                        "detailKind": "fileChange",
                        "operation": "created",
                        "additions": 12,
                        "deletions": 0,
                        "previewHunk": "+fn main() {}",
                    },
                }),
            ),
            json!({
                "kind": "create",
                "additions": 12,
                "deletions": 0,
                "previewHunk": "+fn main() {}",
            }),
        ),
        (
            "move",
            done,
            tool(
                "move",
                "Moved",
                json!({
                    "detail": {
                        "detailKind": "fileChange",
                        "operation": "updated",
                        "originalResources": [resource("src/old.rs")],
                    },
                }),
            ),
            json!({"kind": "move", "originalResources": [resource("src/old.rs")]}),
        ),
        (
            "list",
            done,
            tool(
                "list",
                "Listed",
                json!({"detail": {"detailKind": "list", "entryCount": 7}}),
            ),
            json!({"kind": "list", "entryCount": 7}),
        ),
        (
            "search",
            done,
            tool(
                "search",
                "Search",
                json!({
                    "detail": {
                        "detailKind": "search",
                        "query": "fn main",
                        "matchCount": 3,
                        "truncated": true,
                    },
                }),
            ),
            json!({
                "kind": "search",
                "querySummary": "fn main",
                "matchCount": 3,
                "truncated": true,
            }),
        ),
        (
            "web search",
            done,
            tool(
                "webSearch",
                "Web search",
                json!({
                    "detail": {
                        "detailKind": "webSearch",
                        "query": "mermaid",
                        "sources": [{
                            "title": "Mermaid",
                            "url": "https://mermaid.js.org",
                            "domain": "mermaid.js.org",
                        }],
                    },
                }),
            ),
            json!({
                "kind": "webSearch",
                "query": "mermaid",
                "sources": [{
                    "title": "Mermaid",
                    "url": "https://mermaid.js.org",
                    "domain": "mermaid.js.org",
                }],
            }),
        ),
        (
            "running fetch",
            Some(ToolState::InProgress),
            tool(
                "fetch",
                "WebFetch",
                json!({
                    "detail": {
                        "detailKind": "webFetch",
                        "url": "https://example.com",
                        "title": "Example",
                        "contentType": "text/html",
                    },
                }),
            ),
            json!({
                "kind": "fetch",
                "url": "https://example.com",
                "title": "Example",
                "contentType": "text/html",
            }),
        ),
        (
            "mcp",
            done,
            tool(
                "mcp",
                "desktop_version",
                json!({
                    "detail": {
                        "detailKind": "mcp",
                        "server": "agent-desktop",
                        "tool": "desktop_version",
                        "displayTitle": "Version",
                        "readOnly": true,
                    },
                }),
            ),
            json!({
                "kind": "mcp",
                "serverLabel": "agent-desktop",
                "toolLabel": "desktop_version",
                "displayTitle": "Version",
                "readOnly": true,
            }),
        ),
        (
            "mode",
            done,
            tool(
                "switchMode",
                "Switch",
                json!({
                    "detail": {
                        "detailKind": "switchMode",
                        "modeId": "plan",
                        "modeLabel": "Plan",
                        "planMarkdown": plan,
                    },
                }),
            ),
            json!({
                "kind": "switchMode",
                "modeId": "plan",
                "modeLabel": "Plan",
                "planMarkdown": plan,
            }),
        ),
    ]);
}

#[test]
fn an_edit_counts_the_lines_of_the_diffs_that_follow_it() {
    let edit = |label: &str| tool("edit", label, json!({}));
    let counts = |additions, deletions| json!({"additions": additions, "deletions": deletions});
    let done = Some(ToolState::Completed);
    let waiting = Some(ToolState::WaitingForApproval);
    let cancelled = Some(ToolState::Cancelled);
    assert_projects(vec![
        (
            "failed",
            Some(ToolState::Failed),
            edit("Failed"),
            counts(None, None),
        ),
        (
            "completed",
            done,
            edit("Completed"),
            counts(Some(8), Some(3)),
        ),
        ("diff 1", None, diff(5, 2), json!({})),
        ("diff 2", None, diff(3, 1), json!({})),
        (
            "waiting",
            waiting,
            edit("Waiting"),
            counts(Some(4), Some(1)),
        ),
        ("waiting diff", None, diff(4, 1), json!({})),
        (
            "cancelled",
            cancelled,
            edit("Cancelled"),
            counts(Some(2), Some(0)),
        ),
        ("cancelled diff", None, diff(2, 0), json!({})),
    ]);

    let db = running_chat();
    let mut connection = db.write_connection().unwrap();
    add_item(&mut connection, "edit", done, edit("On the older page"));
    add_item(&mut connection, "diff", None, diff(9, 4));
    for index in 0..255 {
        add_item(&mut connection, &format!("text-{index}"), None, text("x"));
    }
    let newer = load_chat_page(&connection, project(), chat(), None).unwrap();
    let older = load_chat_page(&connection, project(), chat(), newer.next_cursor).unwrap();
    let last = older.turns.as_slice()[0].items.as_slice().last().unwrap();
    let shown = serde_json::to_value(&last.content).unwrap();
    let expected = json!({"label": "On the older page", "additions": 9, "deletions": 4});
    assert_shows(&shown["payload"]["presentation"], &expected, "older page");
}

#[test]
fn sage_agent_tools_show_as_subagent_rows() {
    let call = |category: &str, label: &str, server: Option<&str>, input: Value, output: Value| {
        let detail = server.map(|server| {
            json!({"detailKind": "mcp", "server": server, "tool": label, "readOnly": false})
        });
        json!({
            "kind": "toolCall",
            "payload": {
                "category": category,
                "label": label,
                "inputSummary": input.to_string(),
                "outputSummary": output.to_string(),
                "locations": [],
                "execution": {"detail": detail},
            },
        })
    };
    let subagent = |id: &str, label: &str| json!({"kind": "subagent", "origin": "sageRun", "activityId": id, "label": label});
    let sage = Some("sage-agents");
    let done = Some(ToolState::Completed);
    assert_projects(vec![
        (
            "claude spawn",
            done,
            call(
                "mcp",
                "mcp__sage-agents__sage_spawn_subthread",
                sage,
                json!({"title": "Audit", "harnessId": "antigravity-acp"}),
                json!({"structuredContent": {"subthread": {"subthreadId": "sub-1", "title": "Audit"}}}),
            ),
            subagent("sub-1", "Audit"),
        ),
        (
            "codex message",
            done,
            call(
                "mcp",
                "sage-agents/sage_message_subthread",
                sage,
                json!({"subthreadId": "sub-2", "prompt": "Check edge case"}),
                json!({}),
            ),
            subagent("sub-2", "Sent follow-up to sub-agent"),
        ),
        (
            "pi spawn",
            done,
            call(
                "extension",
                "sage_spawn_subthread",
                None,
                json!({"title": "Pi Worker"}),
                json!({"subthread": {"subthreadId": "sub-3"}}),
            ),
            subagent("sub-3", "Pi Worker"),
        ),
        (
            "another server",
            done,
            call("mcp", "list_prs", Some("github"), json!({}), json!({})),
            json!({"kind": "mcp"}),
        ),
    ]);
}

#[test]
fn a_refused_plan_keeps_the_users_note_apart_from_the_harness_reason() {
    let db = running_chat();
    let mut connection = db.write_connection().unwrap();
    let payload = r#"{"kind":"permissionRequest","payload":{"category":"switchMode","summary":"Exit plan mode","reason":"Harness rationale","isPlanApproval":true,"alwaysAllowScopes":[],"acceptsDenyReason":true}}"#;
    let digest = hex_digest(payload.as_bytes());
    connection
        .execute_batch(&format!(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at)
             VALUES('plan','project','chat','session','turn-1',1,0,'primary','permissionRequest','started','waitingForApproval','plan','{payload}',{bytes},'{digest}',10,10);
             INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,normalized_payload_json,created_at,updated_at)
             SELECT 'request',project_id,chat_id,id,'turn-1',1,binding_digest,'plan','permission',1,'{digest}','asked','{payload}',10,10 FROM agent_sessions;",
            bytes = payload.len(),
        ))
        .unwrap();
    let decline = RequestStateCommand {
        owner: runtime(),
        turn_id: turn("turn-1"),
        request_id: SageServerRequestId::parse("request").unwrap(),
        state: ServerRequestState::DeclinePending,
        kept_answers: None,
        user_deny_note: Some(SafeText::new("note", "Keep it modular").unwrap()),
        now_millis: 11,
    };
    apply_request_state(&mut connection, decline).unwrap();
    let page = load_chat_page(&connection, project(), chat(), None).unwrap();
    let request = &page.turns.as_slice()[0].items.as_slice()[0].content;
    let shown = serde_json::to_value(request).unwrap();
    let expected = json!({
        "isPlanApproval": true,
        "reason": "Harness rationale",
        "userDenyNote": "Keep it modular",
    });
    assert_shows(&shown["payload"], &expected, "refused plan");
}

#[test]
fn every_message_you_sent_is_listed_but_not_the_undone_ones() {
    let db = running_chat();
    {
        let mut connection = db.write_connection().unwrap();
        let attached = "[Attachment: notes.md (text)]\n```\nSecret plan\n```";
        for (id, message) in [("one", "Fix the login"), ("two", attached), ("three", "  ")] {
            let message = json!({"kind": "userPrompt", "payload": {"text": message}});
            add_item(&mut connection, id, None, message);
        }
        add_item(&mut connection, "answer", None, text("Done"));
    }
    let listed = || load_sent_messages(&db, &project(), &chat()).unwrap();
    let texts: Vec<_> = listed().into_iter().map(|message| message.text).collect();
    assert_eq!(texts, ["Fix the login", "notes.md"]);
    assert!(listed().iter().all(|sent| sent.turn_id == "turn-1"));

    end_turn(&db, "turn-1", "native-1");
    let undone = TurnUndoneCommand {
        owner: runtime(),
        turn_id: turn("turn-1"),
        rewind_turns: vec![turn("turn-1")],
        harness_reverted: true,
        cut_at: None,
        now_millis: 540,
    };
    record_turn_undone(&db, &undone).unwrap();
    assert!(listed().is_empty());
}

#[test]
fn a_fork_includes_its_source_turn_and_leaves_out_later_and_undone_ones() {
    let db = running_chat();
    end_turn(&db, "turn-1", "native-1");
    let source = fork_source(&db, &project(), &chat(), &turn("turn-1")).unwrap();
    assert!(source.target.is_none(), "the latest turn needs no cut");

    add_turn(&db.write_connection().unwrap(), "turn-2", 1);
    end_turn(&db, "turn-2", "native-2");
    let target = fork_source(&db, &project(), &chat(), &turn("turn-1"))
        .unwrap()
        .target
        .unwrap();
    assert_eq!(target.native_turn_id, Some(external("native-2")));
    assert_eq!(target.inclusive_native_turn_id, Some(external("native-1")));

    let undone = TurnUndoneCommand {
        owner: runtime(),
        turn_id: turn("turn-2"),
        rewind_turns: vec![turn("turn-2")],
        harness_reverted: false,
        cut_at: Some("d5a1c0de-0000-4000-8000-000000000001".into()),
        now_millis: 540,
    };
    record_turn_undone(&db, &undone).unwrap();
    let after_undo = fork_source(&db, &project(), &chat(), &turn("turn-1")).unwrap();
    assert_eq!(after_undo.target.unwrap().turn_id, turn("turn-2"));
}

#[test]
fn a_forked_chat_keeps_its_history_and_rebinds_in_place_after_each_restart() {
    let db = running_chat();
    end_turn(&db, "turn-1", "native-1");
    let source = fork_source(&db, &project(), &chat(), &turn("turn-1")).unwrap();
    let fork = SageChatId::parse("fork").unwrap();
    {
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        insert_chat_records(&transaction, "project", "fork", "Fork", "{}", 505).unwrap();
        install_fork(&transaction, &source, &fork, &external("fork-0"), 510).unwrap();
        transaction.commit().unwrap();
    }
    let history = load_fork_history(&db, project(), chat(), fork.clone(), None).unwrap();
    assert_eq!(history.turns.as_slice()[0].id, turn("turn-1"));
    let lineage = fork_lineage_for_child(&db, &project(), &fork)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            lineage.parent_chat_id,
            lineage.source_session_id,
            lineage.source_turn_id
        ),
        (chat(), session(), turn("turn-1"))
    );
    assert_eq!(
        resolve_fork_lineage_chat(&db, &project(), &fork, &turn("turn-1")).unwrap(),
        Some((chat(), session()))
    );

    let page = load_chat_page(&db.connection(), project(), fork.clone(), None).unwrap();
    let forked_session = page.current_session_id.unwrap();
    let more_restarts_than_a_chat_has_sessions = 40;
    for restart in 1..=more_restarts_than_a_chat_has_sessions {
        let native = external(&format!("fork-{restart}"));
        let rebound = rebind_fork_external_session(
            &db,
            &project(),
            &fork,
            &forked_session,
            &native,
            515 + restart,
        );
        assert_eq!(rebound.unwrap(), forked_session, "restart {restart}");
    }
    let connection = db.write_connection().unwrap();
    let bound: String = connection
        .query_row(
            "SELECT group_concat(external_session_id) FROM agent_sessions WHERE chat_id='fork'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bound, "fork-40");
    let rebind = "UPDATE agent_sessions SET external_session_id='other' WHERE id='session'";
    assert!(connection.execute(rebind, []).is_err());
}

#[test]
fn a_page_read_while_a_session_starts_shows_the_chat_before_it_and_only_real_damage_is_corrupt() {
    let folder = TestTempDir::new("chat-page-read");
    let path = folder.path().join("sage.db");
    let file = path.to_str().unwrap();
    let source = running_chat();
    source
        .connection()
        .execute("VACUUM INTO ?1", [file])
        .unwrap();
    let writer = Connection::open(&path).unwrap();
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    let mut starts_session = Some(writer);
    let mut reader = Connection::open(&path).unwrap();
    reader
        .authorizer(Some(move |access: AuthContext<'_>| {
            if let AuthAction::Read { table_name: "chat_session_heads", .. } = access.action
                && let Some(writer) = starts_session.take()
            {
                writer
                    .execute_batch(
                        "BEGIN; DELETE FROM chat_session_heads;
                         UPDATE agent_sessions SET state='failed',residency='cold',terminal_at=2;
                         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
                         SELECT 'next',project_id,chat_id,1,binding_id,binding_digest,'next-native',capabilities_json,'ready','cold',2,2
                         FROM agent_sessions WHERE id='session';
                         INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
                         VALUES('project','chat','next',2,2); COMMIT;",
                    )
                    .unwrap();
            }
            Authorization::Allow
        }))
        .unwrap();
    let current = || {
        load_chat_page(&reader, project(), chat(), None)
            .map(|page| page.current_session_id.unwrap().as_str().to_owned())
    };
    assert_eq!(current().unwrap(), "session");
    assert_eq!(current().unwrap(), "next");

    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA foreign_keys=OFF; DROP TRIGGER deny_agent_session_delete; DELETE FROM agent_sessions WHERE id='next';")
        .unwrap();
    assert!(matches!(
        current(),
        Err(StoreError::Corrupt("chat page ownership"))
    ));
}

#[test]
fn batched_history_load_and_incremental_refresh_match_full_projection() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let db = running_chat();
    for ord in 0..10_i64 {
        let tid = format!("turn-{}", ord + 1);
        if ord > 0 {
            let conn = db.write_connection().unwrap();
            add_turn(&conn, &tid, ord);
        }
        {
            let mut conn = db.write_connection().unwrap();
            for (suffix, tool_state, val) in [
                (
                    "p",
                    None,
                    json!({"kind": "userPrompt", "payload": {"text": format!("Prompt {ord}")}}),
                ),
                (
                    "e",
                    Some(ToolState::Completed),
                    tool("edit", "Edit main.rs", json!({})),
                ),
                ("d", None, diff(3 + ord as u64, 1)),
                ("a", None, text(&format!("Answer {ord}"))),
            ] {
                let payload: NormalizedPayload = serde_json::from_value(val).unwrap();
                apply_item_ingress(
                    &mut conn,
                    ItemIngressCommand {
                        owner: runtime(),
                        turn_id: turn(&tid),
                        external_item_id: external(&format!("{tid}-{suffix}")),
                        activity_id: None,
                        lifecycle: if ord == 9 && suffix == "a" {
                            ItemLifecycle::Streaming
                        } else {
                            ItemLifecycle::Completed
                        },
                        tool_state,
                        payload_digest: hex_digest(&serde_json::to_vec(&payload).unwrap()),
                        payload,
                        encoded_payload: None,
                        now_millis: 20 + ord * 100,
                    },
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO acp_turn_usage_snapshots
                 (project_id,chat_id,session_id,turn_id,runtime_epoch,input_tokens,output_tokens,context_window,revision,created_at,updated_at)
                 VALUES('project','chat','session',?1,1,100,50,200000,1,25,25)",
                [&tid],
            )
            .unwrap();
        }
        if ord < 9 {
            end_turn(&db, &tid, &format!("native-{ord}"));
        }
    }

    {
        let mut conn = db.write_connection().unwrap();
        conn.set_prepared_statement_cache_capacity(0);
        let selects = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&selects);
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(ctx.action, AuthAction::Select) {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }))
        .unwrap();
        let page = load_chat_page(&conn, project(), chat(), None).unwrap();
        assert_eq!(page.turns.as_slice().len(), 10);
        assert!(
            selects.load(Ordering::Relaxed) <= 35,
            "expected batched SQL selects, got {}",
            selects.load(Ordering::Relaxed)
        );
        conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
            .unwrap();
        conn.set_prepared_statement_cache_capacity(64);
    }

    let assert_refresh_exact = |prev: &sage_acp_store::MeasuredChatPage, label: &str| {
        let refreshed =
            refresh_chat_page_measured(&db, project(), chat(), &prev.page, &prev.sizes, 0).unwrap();
        let full = load_chat_page_measured(&db, project(), chat(), None, 0).unwrap();
        assert_eq!(refreshed.page, full.page, "{label}: page mismatch");
        assert_eq!(
            refreshed.sizes.turns_bytes, full.sizes.turns_bytes,
            "{label}: turns_bytes"
        );
        assert_eq!(
            refreshed.sizes.turns_bytes,
            serde_json::to_vec(&full.page.turns).unwrap().len(),
            "{label}: exact encoded turns length"
        );
        refreshed
    };

    let mut prev = load_chat_page_measured(&db, project(), chat(), None, 0).unwrap();
    for (label, ext, lifecycle, val) in [
        (
            "stream delta",
            "turn-10-a",
            ItemLifecycle::Streaming,
            text("Answer 9 + streaming delta"),
        ),
        (
            "live diff",
            "turn-10-d2",
            ItemLifecycle::Completed,
            diff(7, 2),
        ),
    ] {
        let mut conn = db.write_connection().unwrap();
        let payload: NormalizedPayload = serde_json::from_value(val).unwrap();
        apply_item_ingress(
            &mut conn,
            ItemIngressCommand {
                owner: runtime(),
                turn_id: turn("turn-10"),
                external_item_id: external(ext),
                activity_id: None,
                lifecycle,
                tool_state: None,
                payload_digest: hex_digest(&serde_json::to_vec(&payload).unwrap()),
                payload,
                encoded_payload: None,
                now_millis: 2000,
            },
        )
        .unwrap();
        drop(conn);
        prev = assert_refresh_exact(&prev, label);
    }
    end_turn(&db, "turn-10", "native-9");
    prev = assert_refresh_exact(&prev, "turn completed");
    {
        let mut conn = db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        record_native_turn(&tx, &owner("turn-1"), &external("native-0"), 3000).unwrap();
        tx.commit().unwrap();
    }
    let _ = assert_refresh_exact(&prev, "late fact on terminal turn");
}

#[test]
fn large_running_turn_refreshes_exact_via_index() {
    let db = running_chat();
    {
        let conn = db.write_connection().unwrap();
        let payload = serde_json::to_string(&text("chunk")).unwrap();
        let digest = hex_digest(payload.as_bytes());
        for ord in 0..400_i64 {
            conn.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
                   updated_at,terminal_at)
                 VALUES(?1,'project','chat','session','turn-1',1,?2,'primary','text',
                   'completed',?3,?4,?5,1,1,1)",
                rusqlite::params![
                    format!("i-big-{ord}"),
                    ord,
                    payload,
                    payload.len() as i64,
                    digest
                ],
            )
            .unwrap();
        }
    }

    let prev = load_chat_page_measured(&db, project(), chat(), None, 0).unwrap();
    let refreshed =
        refresh_chat_page_measured(&db, project(), chat(), &prev.page, &prev.sizes, 0).unwrap();
    let full = load_chat_page_measured(&db, project(), chat(), None, 0).unwrap();
    assert_eq!(refreshed.page, full.page);
    assert_eq!(refreshed.sizes.turns_bytes, full.sizes.turns_bytes);
    assert_eq!(
        refreshed.page.turns.as_slice()[0].items.as_slice().len(),
        256
    );

    let conn = db.read_connection();
    let plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT i.id FROM items i
             WHERE i.project_id='project' AND i.chat_id='chat'
               AND i.session_id='session' AND i.turn_id='turn-1'
             ORDER BY i.ordinal DESC, i.id DESC LIMIT 257",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let joined = plan.join(" | ");
    assert!(
        !joined.contains("USE TEMP B-TREE")
            && (joined.contains("idx_items_owner") || joined.contains("sqlite_autoindex_items")),
        "expected indexed reverse scan without temp B-tree sort, got: {joined}"
    );
}

#[test]
fn restarted_on_page_subagent_invalidates_cached_turn_on_persist_snapshot() {
    use sage_acp_protocol::codex_protocol::{ChildTranscriptSnapshot, ChildTurn};
    use sage_acp_store::{ChildTranscriptScope, ItemContent, persist_snapshot};

    let db = running_chat();
    {
        let conn = db.write_connection().unwrap();
        conn.execute(
            "UPDATE turns SET state='completed',terminal_at=1 WHERE id='turn-1'",
            [],
        )
        .unwrap();
        let collab = r#"{"kind":"collaboration","payload":{"label":"worker","message":null,"receiverLabels":[],"operation":"started","agentKey":"worker"}}"#;
        let collab_digest = hex_digest(collab.as_bytes());
        conn.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,
               updated_at,terminal_at)
             VALUES('i-sub','project','chat','session','turn-1',1,0,'primary','collaboration',
               'completed',?1,?2,?3,1,1,1)",
            rusqlite::params![collab, collab.len() as i64, collab_digest],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO acp_child_thread_owners(native_child_thread_id,project_id,chat_id,session_id,
               runtime_epoch,parent_thread_id,source,created_at)
             VALUES('worker','project','chat','session',1,'native-session','codexSubAgentActivity',1);
             INSERT INTO acp_child_thread_bindings(native_child_thread_id,project_id,chat_id,session_id,
               turn_id,runtime_epoch,item_id,created_at)
             VALUES('worker','project','chat','session','turn-1',1,'i-sub',1);
             INSERT INTO acp_child_thread_states(native_child_thread_id,project_id,chat_id,session_id,
               runtime_epoch,turn_id,turn_ordinal,state,spawn_ended,ended_at,ended_turns)
             VALUES('worker','project','chat','session',1,'c-1',0,'completed',1,2,'[\"c-1\"]');",
        )
        .unwrap();
    }

    let prev = load_chat_page_measured(&db, project(), chat(), None, 0).unwrap();
    let scope = ChildTranscriptScope {
        owner: runtime(),
        item_id: "i-sub".into(),
        child_thread_id: "worker".into(),
        parent_thread_id: "native-session".into(),
    };
    let snapshot = ChildTranscriptSnapshot {
        child_thread_id: "worker".into(),
        parent_thread_id: "native-session".into(),
        turns: vec![
            ChildTurn {
                id: "c-1".into(),
                status: "completed".into(),
                items: Vec::new(),
            },
            ChildTurn {
                id: "c-2".into(),
                status: "inProgress".into(),
                items: Vec::new(),
            },
        ],
        retention_limited: false,
    };
    let _ = persist_snapshot(&db, &scope, &snapshot, 100).unwrap();

    let refreshed =
        refresh_chat_page_measured(&db, project(), chat(), &prev.page, &prev.sizes, 0).unwrap();
    let full = load_chat_page_measured(&db, project(), chat(), None, 0).unwrap();
    assert_eq!(refreshed.page, full.page);
    let state = refreshed
        .page
        .turns
        .as_slice()
        .iter()
        .flat_map(|t| t.items.as_slice())
        .find_map(|item| match &item.content {
            ItemContent::Collaboration { agent_states, .. } => {
                agent_states.as_slice().first().map(|(_, s)| s.as_str())
            }
            _ => None,
        });
    assert_eq!(state, Some("running"));
}

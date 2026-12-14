//! PAR-01 foundation contract tests:
//! 1. Protocol serde round-trip + forward-compat `ToolDetail::Unknown` + `ToolCategory::{Create, List}`.
//! 2. Lossless SQLite v40 persist -> `load_chat_page` projection for real-shaped v40 legacy rows
//!    (`text`, >512 B `plan`, `collaboration`, `toolCall`, `thoughtSummary`, `error`) and all new PAR-01
//!    payloads without copying command/input text into output summaries.

use std::path::Path;

use rusqlite::params;
use sage_acp_protocol::{
    contract::{
        BoundedVec, ClientIntentId, ProjectionRevision, RequiredText, RuntimeEpoch, SafeText,
        SageChatId, SageProjectId, SageRootId, SageTurnId,
    },
    declared_test::CommandActivity,
    intent::{
        AuthExpired, BindingId, ErrorReason, ExternalId, FileChangeOperation, MAX_WEB_SOURCES,
        NormalizedPayload, SafeResourceLocation, SafeResourceRef, TextPhase, ToolCategory,
        ToolDetail, ToolExecution, WebSource,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, ItemContent, ItemIngressCommand,
    StartSessionCommand, ToolPresentation, activate_session, apply_item_ingress,
    complete_activation, insert_chat_records, insert_project_row, load_chat_page,
    open_migrated_database, seed_empty_project, start_session,
};

fn capabilities_json() -> String {
    let raw = r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#;
    let parsed: sage_acp_protocol::intent::CapabilitySnapshotV1 =
        serde_json::from_str(raw).expect("valid CapabilitySnapshotV1");
    serde_json::to_string(&parsed).unwrap()
}

fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

#[test]
fn par01_protocol_round_trip_and_forward_compat_contract() {
    for (wire, expected) in [
        ("create", ToolCategory::Create),
        ("list", ToolCategory::List),
        ("listFiles", ToolCategory::List),
        ("list_files", ToolCategory::List),
    ] {
        assert_eq!(ToolCategory::from_wire(wire), expected);
    }

    // Future ToolDetail variants decode leniently as Unknown instead of breaking older builds.
    let future_exec: ToolExecution = serde_json::from_str(
        r#"{"detail":{"detailKind":"futureToolKind","extra":42},"exitCode":0}"#,
    )
    .expect("future detailKind decodes leniently");
    assert_eq!(future_exec.detail.as_deref(), Some(&ToolDetail::Unknown));
    assert_eq!(future_exec.exit_code, Some(0));

    let auth_err = NormalizedPayload::Error {
        kind: None,
        code: SafeText::new("code", "auth_expired").unwrap(),
        message: SafeText::new("msg", "OAuth token expired").unwrap(),
        retryable: false,
        reason: Some(ErrorReason::AuthExpired(AuthExpired {
            harness_display_name: Some(SafeText::new("harness", "Pi").unwrap()),
            provider: Some(SafeText::new("provider", "Anthropic").unwrap()),
        })),
    };
    let wire = serde_json::to_string(&auth_err).unwrap();
    assert_eq!(
        serde_json::from_str::<NormalizedPayload>(&wire).unwrap(),
        auth_err
    );
}

#[test]
fn par01_store_v40_rows_and_lossless_tool_detail_contract() {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("open migrated db");
    let mut conn = db.write_connection().unwrap();

    let project_id = SageProjectId::parse("proj-par01").unwrap();
    let root_id = SageRootId::parse("root-par01").unwrap();
    let chat_id = SageChatId::parse("chat-par01").unwrap();
    let turn_id = SageTurnId::parse("turn-par01").unwrap();
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let hex64 = "a".repeat(64);

    {
        let tx = conn.transaction().unwrap();
        insert_project_row(&tx, project_id.as_str(), "Demo", 1).unwrap();
        seed_empty_project(&tx, project_id.as_str(), None, 1).unwrap();
        tx.execute(
            "INSERT INTO project_roots(id, project_id, absolute_path, canonical_key, ordinal)
             VALUES(?1, ?2, 'D:\\repo', 'd:/repo', 0)",
            params![root_id.as_str(), project_id.as_str()],
        )
        .unwrap();
        insert_chat_records(
            &tx,
            project_id.as_str(),
            chat_id.as_str(),
            "PAR-01",
            "{}",
            1,
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let started = start_session(
        &mut conn,
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::new(0).unwrap(),
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("binding", "codex-app-server").unwrap(),
            binding_digest: hex64.clone(),
            harness_version: Some(SafeText::new("ver", "1.0.0").unwrap()),
            model_id: None,
            now_millis: 2,
        },
    )
    .unwrap();
    let session_id = started.session_id;
    activate_session(
        &mut conn,
        ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::new(),
            session_id: session_id.clone(),
            runtime_epoch,
            artifact_digest: hex64.clone(),
            now_millis: 3,
        },
    )
    .unwrap();
    complete_activation(
        &mut conn,
        CompleteActivationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch,
            binding_digest: hex64.clone(),
            artifact_digest: hex64.clone(),
            external_session_id: ExternalId::new("ext", "ext-sess-1").unwrap(),
            capabilities_json: capabilities_json(),
            now_millis: 4,
        },
    )
    .unwrap();
    conn.execute(
        "INSERT INTO turns(id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id, state, delivery_state, revision, created_at, updated_at, terminal_at)
         VALUES(?1, ?2, ?3, ?4, 1, 0, ?5, 'running', 'correlated', 1, 5, 20, NULL)",
        params![turn_id.as_str(), project_id.as_str(), chat_id.as_str(), session_id.as_str(), ClientIntentId::new().as_str()],
    )
    .unwrap();

    // 1. Real-shaped legacy v40 rows inserted directly into SQLite (no new PAR-01 fields).
    let long_plan_md = format!("# Full Plan\n\n{}", "Step detail line.\n".repeat(48));
    assert!(long_plan_md.len() > 512);
    let legacy_plan_json =
        serde_json::json!({"kind": "plan", "payload": {"summary": long_plan_md}}).to_string();
    let legacy_rows: &[(&str, &str, Option<&str>, &str)] = &[
        (
            "v40-text",
            "text",
            None,
            r#"{"kind":"text","payload":{"text":"Legacy v40 text"}}"#,
        ),
        ("v40-plan", "plan", None, &legacy_plan_json),
        (
            "v40-collab",
            "collaboration",
            None,
            r#"{"kind":"collaboration","payload":{"label":"Subagent","message":"Audit","receiverLabels":["Scout"],"model":"gpt-6.3-astra","reasoningEffort":"high"}}"#,
        ),
        (
            "v40-exec",
            "toolCall",
            Some("completed"),
            r#"{"kind":"toolCall","payload":{"category":"execute","label":"git status","inputSummary":"git status","outputSummary":"M src/lib.rs","locations":[],"execution":{"exitCode":0}}}"#,
        ),
        (
            "v40-thought",
            "thoughtSummary",
            None,
            r#"{"kind":"thoughtSummary","payload":{"summary":"pondering"}}"#,
        ),
        (
            "v40-error",
            "error",
            None,
            r#"{"kind":"error","payload":{"code":"provider","message":"oops","retryable":true}}"#,
        ),
    ];
    for (idx, (id, kind, ts, json)) in legacy_rows.iter().enumerate() {
        let decoded: NormalizedPayload = serde_json::from_str(json).expect("v40 payload decodes");
        let reencoded = serde_json::to_string(&decoded).unwrap();
        assert_eq!(
            serde_json::from_str::<NormalizedPayload>(&reencoded).unwrap(),
            decoded,
            "v40 row {id} must survive JSON round-trip"
        );
        conn.execute(
            "INSERT INTO items(id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, origin, activity_id, kind, lifecycle, tool_state, external_item_id, payload_json, payload_bytes, payload_digest, revision, created_at, updated_at, terminal_at)
             VALUES(?1, ?2, ?3, ?4, ?5, 1, ?6, 'primary', NULL, ?7, 'completed', ?8, ?1, ?9, ?10, ?11, 1, 5, 5, 5)",
            params![
                id, project_id.as_str(), chat_id.as_str(), session_id.as_str(), turn_id.as_str(),
                idx as i64, kind, ts, json, json.len() as i64, sha256_hex(json),
            ],
        )
        .unwrap();
    }

    // 2. New PAR-01 payloads persisted via real item ingress.
    let loc = SafeResourceLocation::Resource {
        resource: SafeResourceRef::new(root_id.clone(), "src/main.rs").unwrap(),
    };
    let old_loc = SafeResourceLocation::Resource {
        resource: SafeResourceRef::new(root_id.clone(), "src/old.rs").unwrap(),
    };
    let diff_loc = SafeResourceLocation::Resource {
        resource: SafeResourceRef::new(root_id, "src/lib.rs").unwrap(),
    };
    let locs = |items: Vec<SafeResourceLocation>| BoundedVec::new("locations", items).unwrap();
    let mk_edit = |label: &str, out: Option<&str>| NormalizedPayload::ToolCall {
        category: ToolCategory::Edit,
        label: SafeText::new("label", label).unwrap(),
        input_summary: None,
        output_summary: out.map(|s| SafeText::new("err", s).unwrap()),
        locations: locs(vec![diff_loc.clone()]),
        command_activity: CommandActivity::default(),
        execution: ToolExecution::default(),
    };
    let mk_diff = |sum: &str, add: u64, del: u64| {
        NormalizedPayload::file_summary_only(
            sage_acp_protocol::intent::FileChangeFacts {
                resource: diff_loc.clone(),
                summary: SafeText::new("sum", sum).unwrap(),
                additions: Some(add),
                deletions: Some(del),
                operation: FileChangeOperation::Updated,
            },
            false,
        )
    };
    let fixtures: Vec<(&str, NormalizedPayload, Option<ToolState>)> = vec![
        (
            "text-commentary",
            NormalizedPayload::Text {
                text: SafeText::new("text", "Checking repo").unwrap(),
                phase: Some(TextPhase::Commentary),
            },
            None,
        ),
        (
            "thought-encrypted",
            NormalizedPayload::ThoughtSummary {
                summary: SafeText::new("summary", "").unwrap(),
                duration_ms: Some(4_200),
                estimated_tokens: Some(380),
            },
            None,
        ),
        (
            "tool-read",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Read,
                label: SafeText::new("label", "Read src/main.rs").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![loc.clone()]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::Read {
                        line_start: Some(10),
                        line_end: Some(42),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-create",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Create,
                label: SafeText::new("label", "Created src/main.rs").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![loc.clone()]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::FileChange {
                        operation: FileChangeOperation::Created,
                        additions: Some(12),
                        deletions: Some(0),
                        preview_hunk: Some(SafeText::new("hunk", "+fn main() {}").unwrap()),
                        original_resources: BoundedVec::default(),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-move",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Move,
                label: SafeText::new("label", "Moved src/old.rs to src/main.rs").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![loc.clone()]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::FileChange {
                        operation: FileChangeOperation::Updated,
                        additions: None,
                        deletions: None,
                        preview_hunk: None,
                        original_resources: locs(vec![old_loc.clone()]),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-edit-failed",
            mk_edit("Edited src/lib.rs", Some("old_string not found")),
            Some(ToolState::Failed),
        ),
        (
            "tool-edit-derived",
            mk_edit("Edited src/lib.rs", None),
            Some(ToolState::Completed),
        ),
        (
            "tool-edit-derived-diff",
            mk_diff("Edited src/lib.rs", 5, 2),
            None,
        ),
        (
            "tool-edit-derived-diff-2",
            mk_diff("Edited src/lib.rs part 2", 3, 1),
            None,
        ),
        (
            "tool-edit-waiting",
            mk_edit("Waiting edit", None),
            Some(ToolState::WaitingForApproval),
        ),
        (
            "tool-edit-waiting-diff",
            mk_diff("Waiting diff", 4, 1),
            None,
        ),
        (
            "tool-edit-cancelled",
            mk_edit("Cancelled edit", None),
            Some(ToolState::Cancelled),
        ),
        (
            "tool-edit-cancelled-diff",
            mk_diff("Cancelled diff", 2, 0),
            None,
        ),
        (
            "tool-list",
            NormalizedPayload::ToolCall {
                category: ToolCategory::List,
                label: SafeText::new("label", "Listed src").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![loc.clone()]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::List {
                        entry_count: Some(7),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-search",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Search,
                label: SafeText::new("label", "Search fn main").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![loc]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::Search {
                        query: SafeText::new("query", "fn main").unwrap(),
                        match_count: Some(3),
                        truncated: true,
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-exec",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Execute,
                label: SafeText::new("label", "powershell -Command git status").unwrap(),
                input_summary: Some(SafeText::new("in", "git status").unwrap()),
                output_summary: Some(SafeText::new("out", "On branch main").unwrap()),
                locations: Default::default(),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    exit_code: Some(0),
                    detail: Some(Box::new(ToolDetail::Execute {
                        display_command: Some(SafeText::new("cmd", "git status").unwrap()),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-web-search",
            NormalizedPayload::ToolCall {
                category: ToolCategory::WebSearch,
                label: SafeText::new("label", "Web search").unwrap(),
                input_summary: Some(SafeText::new("in", "mermaid").unwrap()),
                output_summary: None,
                locations: Default::default(),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::WebSearch {
                        query: SafeText::new("q", "mermaid").unwrap(),
                        sources: BoundedVec::<WebSource, MAX_WEB_SOURCES>::new(
                            "sources",
                            vec![WebSource {
                                title: SafeText::new("t", "Mermaid").unwrap(),
                                url: RequiredText::new("u", "https://mermaid.js.org").unwrap(),
                                domain: SafeText::new("d", "mermaid.js.org").unwrap(),
                            }],
                        )
                        .unwrap(),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-fetch-running",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Fetch,
                label: SafeText::new("label", "WebFetch").unwrap(),
                input_summary: Some(SafeText::new("in", "https://example.com").unwrap()),
                output_summary: None,
                locations: Default::default(),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::WebFetch {
                        url: RequiredText::new("u", "https://example.com").unwrap(),
                        title: Some(SafeText::new("t", "Example").unwrap()),
                        content_type: Some(SafeText::new("ct", "text/html").unwrap()),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::InProgress),
        ),
        (
            "tool-mcp",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Mcp,
                label: SafeText::new("label", "desktop_version").unwrap(),
                input_summary: Some(SafeText::new("in", "{}").unwrap()),
                output_summary: Some(SafeText::new("out", "1.3.1").unwrap()),
                locations: Default::default(),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::Mcp {
                        server: SafeText::new("s", "agent-desktop").unwrap(),
                        tool: SafeText::new("t", "desktop_version").unwrap(),
                        display_title: Some(SafeText::new("dt", "Version").unwrap()),
                        read_only: true,
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-mode",
            NormalizedPayload::ToolCall {
                category: ToolCategory::SwitchMode,
                label: SafeText::new("label", "Switch").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: Default::default(),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::SwitchMode {
                        mode_id: Some(SafeText::new("m", "plan").unwrap()),
                        mode_label: Some(SafeText::new("ml", "Plan").unwrap()),
                        plan_markdown: Some(SafeText::new("pm", &long_plan_md).unwrap()),
                    })),
                    ..Default::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "error-auth",
            NormalizedPayload::Error {
                kind: None,
                code: SafeText::new("c", "auth_expired").unwrap(),
                message: SafeText::new("m", "Expired").unwrap(),
                retryable: false,
                reason: Some(ErrorReason::AuthExpired(AuthExpired {
                    harness_display_name: Some(SafeText::new("h", "Pi").unwrap()),
                    provider: Some(SafeText::new("p", "Anthropic").unwrap()),
                })),
            },
            None,
        ),
    ];

    let ingress = |conn: &mut rusqlite::Connection,
                   key: &str,
                   payload: NormalizedPayload,
                   tool_state: Option<ToolState>,
                   now_millis: i64| {
        let json = serde_json::to_string(&payload).unwrap();
        let lifecycle = if tool_state.is_some_and(|state| !state.is_terminal()) {
            ItemLifecycle::Streaming
        } else {
            ItemLifecycle::Completed
        };
        apply_item_ingress(
            conn,
            ItemIngressCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                runtime_epoch,
                external_item_id: ExternalId::new("ext", key).unwrap(),
                activity_id: None,
                lifecycle,
                tool_state,
                payload,
                payload_digest: sha256_hex(&json),
                encoded_payload: None,
                now_millis,
            },
        )
        .unwrap();
    };
    for (idx, (key, payload, tool_state)) in fixtures.into_iter().enumerate() {
        ingress(&mut conn, key, payload, tool_state, 10 + idx as i64);
    }

    let page = load_chat_page(&conn, project_id.clone(), chat_id.clone(), None).unwrap();
    let items = page.turns.as_slice()[0].items.as_slice();
    assert_eq!(items.len(), 27);

    // Every inserted legacy v40 row decodes losslessly in order.
    assert!(matches!(
        &items[0].content,
        ItemContent::Text { text, phase: None, .. } if text.as_str() == "Legacy v40 text"
    ));
    assert!(matches!(
        &items[1].content,
        ItemContent::Plan { markdown: Some(md), .. } if md.as_str().len() > 512 && md.as_str() == long_plan_md
    ));
    assert!(matches!(
        &items[2].content,
        ItemContent::Collaboration { model: Some(m), reasoning_effort: Some(r), .. }
            if m.as_str() == "gpt-6.3-astra" && r.as_str() == "high"
    ));
    assert!(matches!(
        &items[3].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Execute { display_command: None, exit_code: Some(0), .. },
            input_summary: Some(inp),
            output_summary: Some(out),
        } if inp.as_str() == "git status" && out.as_str() == "M src/lib.rs"
    ));
    assert!(matches!(
        &items[4].content,
        ItemContent::ThoughtSummary { summary, duration_ms: None, estimated_tokens: None }
            if summary.as_str() == "pondering"
    ));
    assert!(matches!(
        &items[5].content,
        ItemContent::Error { code, message, reason: None, .. }
            if code.as_str() == "provider" && message.as_str() == "oops"
    ));

    // New PAR-01 rows project losslessly in exact order without copying input into output.
    assert!(matches!(
        &items[6].content,
        ItemContent::Text {
            phase: Some(TextPhase::Commentary),
            ..
        }
    ));
    assert!(matches!(
        &items[7].content,
        ItemContent::ThoughtSummary {
            summary,
            duration_ms: Some(4_200),
            estimated_tokens: Some(380),
        } if summary.as_str().is_empty()
    ));
    assert!(matches!(
        &items[8].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Read {
                line_start: Some(10),
                line_end: Some(42),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &items[9].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Create {
                additions: Some(12),
                deletions: Some(0),
                preview_hunk: Some(hunk),
                ..
            },
            ..
        } if hunk.as_str() == "+fn main() {}"
    ));
    assert!(matches!(
        &items[10].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Move { original_resources, .. },
            ..
        } if original_resources.as_slice() == std::slice::from_ref(&old_loc)
    ));
    // Reproducer (W20-1 + W21-A2): failed edit steals nothing; retry sums BOTH diffs (+8/-3);
    // WaitingForApproval (+4/-1) and Cancelled-after-write (+2/-0) edits also receive their counts.
    assert!(matches!(
        &items[11].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Edit {
                additions: None,
                deletions: None,
                ..
            },
            ..
        }
    ));
    assert_eq!(items[11].tool_state, Some(ToolState::Failed));
    assert!(matches!(
        &items[12].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Edit { label, additions: Some(8), deletions: Some(3), .. },
            ..
        } if label.as_str() == "Edited src/lib.rs"
    ));
    assert!(matches!(
        &items[13].content,
        ItemContent::FileChangeDiff { .. }
    ));
    assert!(matches!(
        &items[14].content,
        ItemContent::FileChangeDiff { .. }
    ));
    assert!(matches!(
        &items[15].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Edit {
                additions: Some(4),
                deletions: Some(1),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &items[16].content,
        ItemContent::FileChangeDiff { .. }
    ));
    assert!(matches!(
        &items[17].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Edit {
                additions: Some(2),
                deletions: Some(0),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &items[18].content,
        ItemContent::FileChangeDiff { .. }
    ));
    assert!(matches!(
        &items[19].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::List {
                entry_count: Some(7),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &items[20].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Search { query_summary, match_count: Some(3), truncated: true, .. },
            ..
        } if query_summary.as_str() == "fn main"
    ));
    assert!(matches!(
        &items[21].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Execute { display_command: Some(cmd), exit_code: Some(0), .. },
            output_summary: Some(out),
            ..
        } if cmd.as_str() == "git status" && out.as_str() == "On branch main"
    ));
    assert!(matches!(
        &items[22].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::WebSearch { query: Some(q), sources, .. },
            ..
        } if q.as_str() == "mermaid"
            && sources.as_slice().len() == 1
            && sources.as_slice()[0].domain.as_str() == "mermaid.js.org"
    ));
    assert!(matches!(
        &items[23].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Fetch { url: Some(u), title: Some(t), content_type: Some(ct), .. },
            output_summary: None,
            ..
        } if u.as_str() == "https://example.com" && t.as_str() == "Example" && ct.as_str() == "text/html"
    ));
    assert!(matches!(
        &items[24].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Mcp { server_label, tool_label, display_title: Some(dt), read_only: true, .. },
            input_summary: Some(inp),
            output_summary: Some(out),
        } if server_label.as_str() == "agent-desktop" && tool_label.as_str() == "desktop_version" && dt.as_str() == "Version" && inp.as_str() == "{}" && out.as_str() == "1.3.1"
    ));
    assert!(matches!(
        &items[25].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::SwitchMode { mode_id: Some(mid), mode_label: Some(mlbl), plan_markdown: Some(pm), .. },
            ..
        } if mid.as_str() == "plan" && mlbl.as_str() == "Plan" && pm.as_str() == long_plan_md
    ));
    assert!(matches!(
        &items[26].content,
        ItemContent::Error { reason: Some(ErrorReason::AuthExpired(a)), .. }
            if a.harness_display_name.as_ref().map(SafeText::as_str) == Some("Pi")
                && a.provider.as_ref().map(SafeText::as_str) == Some("Anthropic")
    ));

    // W21-A2 cross-page split (>256 items): Edit on older page still receives its FileChangeDiff on newer page.
    ingress(
        &mut conn,
        "boundary-edit",
        mk_edit("Boundary edit", None),
        Some(ToolState::Completed),
        90,
    );
    ingress(
        &mut conn,
        "boundary-diff",
        mk_diff("Boundary diff", 9, 4),
        None,
        91,
    );
    for i in 0..255 {
        let text = NormalizedPayload::Text {
            text: SafeText::new("t", format!("pad {i}")).unwrap(),
            phase: None,
        };
        ingress(&mut conn, &format!("pad-{i}"), text, None, 100 + i);
    }
    let newer_page = load_chat_page(&conn, project_id.clone(), chat_id.clone(), None).unwrap();
    let older_page = load_chat_page(&conn, project_id, chat_id, newer_page.next_cursor).unwrap();
    let older_items = older_page.turns.as_slice()[0].items.as_slice();
    assert!(matches!(
        &older_items.last().unwrap().content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Edit { label, additions: Some(9), deletions: Some(4), .. },
            ..
        } if label.as_str() == "Boundary edit"
    ));
}

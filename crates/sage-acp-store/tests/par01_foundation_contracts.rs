//! PAR-01 foundation contract tests:
//! 1. Protocol serde round-trip & v40 legacy row backward compatibility for `ToolCategory::{Create, List}`,
//!    all `ToolDetail` variants, `TextPhase`, `ThoughtSummary.{duration_ms, estimated_tokens}`,
//!    and `ErrorReason::AuthExpired`.
//! 2. Lossless SQLite v40 persist -> `load_chat_page` projection for every `ToolDetail` variant,
//!    full `Plan` markdown (>512 B), `Collaboration.{model, reasoning_effort}`,
//!    empty-text `ThoughtSummary` duration/tokens, and `ErrorReason::AuthExpired`.

use std::path::Path;

use rusqlite::params;
use sage_acp_protocol::{
    contract::{
        BoundedVec, ClientIntentId, ProjectionRevision, RequiredText, RuntimeEpoch, SafeText,
        SageChatId, SageProjectId, SageRootId, SageTurnId,
    },
    declared_test::CommandActivity,
    intent::{
        AuthExpired, BindingId, ErrorKind, ErrorReason, ExternalId, FileChangeOperation,
        MAX_WEB_SOURCES, NormalizedPayload, SafeResourceLocation, SafeResourceRef, TextPhase,
        ToolCategory, ToolDetail, ToolExecution, WebSource,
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
fn par01_protocol_round_trip_and_v40_legacy_backward_compat() {
    assert_eq!(ToolCategory::from_wire("create"), ToolCategory::Create);
    assert_eq!(ToolCategory::from_wire("list"), ToolCategory::List);
    assert_eq!(ToolCategory::from_wire("listFiles"), ToolCategory::List);
    assert_eq!(ToolCategory::from_wire("list_files"), ToolCategory::List);

    // Real-shaped v40 rows without new PAR-01 optional fields decode cleanly.
    for legacy_json in [
        r#"{"kind":"text","payload":{"text":"hello v40"}}"#,
        r#"{"kind":"thoughtSummary","payload":{"summary":"pondering"}}"#,
        r#"{"kind":"error","payload":{"code":"provider","message":"oops","retryable":true}}"#,
        r#"{"kind":"toolCall","payload":{"category":"execute","label":"git status","inputSummary":"git status","locations":[]}}"#,
    ] {
        let decoded: NormalizedPayload =
            serde_json::from_str(legacy_json).expect("legacy v40 payload must decode");
        let reencoded = serde_json::to_string(&decoded).unwrap();
        let reparsed: NormalizedPayload = serde_json::from_str(&reencoded).unwrap();
        assert_eq!(decoded, reparsed);
    }

    // ErrorReason::AuthExpired round-trips cleanly.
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
fn par01_store_projects_tool_details_plan_markdown_collaboration_and_v40_rows_losslessly() {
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
            "PAR-01 chat",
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
            capabilities_json: capabilities_json().to_owned(),
            now_millis: 4,
        },
    )
    .unwrap();
    conn.execute(
        "INSERT INTO turns(id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id, state, delivery_state, revision, created_at, updated_at, terminal_at)
         VALUES(?1, ?2, ?3, ?4, 1, 0, ?5, 'running', 'correlated', 1, 5, 20, NULL)",
        params![
            turn_id.as_str(),
            project_id.as_str(),
            chat_id.as_str(),
            session_id.as_str(),
            ClientIntentId::new().as_str(),
        ],
    )
    .unwrap();

    // 1. Insert a real-shaped legacy v40 row directly into SQLite (no phase/detail/reason fields).
    let legacy_json = r#"{"kind":"text","payload":{"text":"Legacy v40 text"}}"#;
    conn.execute(
        "INSERT INTO items(id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, origin, activity_id, kind, lifecycle, tool_state, external_item_id, payload_json, payload_bytes, payload_digest, revision, created_at, updated_at, terminal_at)
         VALUES('item-legacy-v40', ?1, ?2, ?3, ?4, 1, 0, 'primary', NULL, 'text', 'completed', NULL, 'ext-legacy', ?5, ?6, ?7, 1, 5, 5, 5)",
        params![
            project_id.as_str(),
            chat_id.as_str(),
            session_id.as_str(),
            turn_id.as_str(),
            legacy_json,
            legacy_json.len() as i64,
            sha256_hex(legacy_json),
        ],
    )
    .unwrap();

    let loc = SafeResourceLocation::Resource {
        resource: SafeResourceRef::new(root_id.clone(), "src/main.rs").unwrap(),
    };
    let locs = |items: Vec<SafeResourceLocation>| BoundedVec::new("locations", items).unwrap();

    let long_plan_md = format!("# Full Plan\n\n{}", "Step detail line.\n".repeat(60));
    assert!(long_plan_md.len() > 512);

    let fixtures: Vec<(&str, NormalizedPayload, Option<ToolState>)> = vec![
        (
            "text-commentary",
            NormalizedPayload::Text {
                text: SafeText::new("text", "Checking repo layout").unwrap(),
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
            "plan-long",
            NormalizedPayload::Plan {
                summary: SafeText::new("plan", &long_plan_md).unwrap(),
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
                    ..ToolExecution::default()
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
                        diff_item_id: Some(ExternalId::new("diff", "diff-1").unwrap()),
                        preview_hunk: Some(SafeText::new("hunk", "+fn main() {}").unwrap()),
                    })),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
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
                    ..ToolExecution::default()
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
                locations: locs(vec![loc.clone()]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::Search {
                        query: SafeText::new("query", "fn main").unwrap(),
                        match_count: Some(3),
                        truncated: true,
                    })),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-exec",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Execute,
                label: SafeText::new("label", "powershell.exe -Command 'git status'").unwrap(),
                input_summary: Some(SafeText::new("in", "git status").unwrap()),
                output_summary: None,
                locations: locs(vec![]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    exit_code: Some(0),
                    display_command: Some(Box::new(SafeText::new("cmd", "git status").unwrap())),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-websearch",
            NormalizedPayload::ToolCall {
                category: ToolCategory::WebSearch,
                label: SafeText::new("label", "rust gpui").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::WebSearch {
                        query: SafeText::new("q", "rust gpui").unwrap(),
                        sources: BoundedVec::<WebSource, MAX_WEB_SOURCES>::new(
                            "sources",
                            vec![WebSource {
                                title: SafeText::new("t", "GPUI Docs").unwrap(),
                                url: RequiredText::new("u", "https://gpui.rs").unwrap(),
                                domain: SafeText::new("d", "gpui.rs").unwrap(),
                            }],
                        )
                        .unwrap(),
                    })),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-webfetch",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Fetch,
                label: SafeText::new("label", "Fetch gpui.rs").unwrap(),
                input_summary: None,
                output_summary: Some(SafeText::new("out", "GPUI overview").unwrap()),
                locations: locs(vec![]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::WebFetch {
                        url: RequiredText::new("u", "https://gpui.rs").unwrap(),
                        title: Some(SafeText::new("t", "GPUI").unwrap()),
                        content_type: Some(SafeText::new("ct", "text/html").unwrap()),
                    })),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-mcp",
            NormalizedPayload::ToolCall {
                category: ToolCategory::Mcp,
                label: SafeText::new("label", "docs/search").unwrap(),
                input_summary: Some(SafeText::new("args", r#"{"q":"gpui"}"#).unwrap()),
                output_summary: Some(SafeText::new("res", "3 hits").unwrap()),
                locations: locs(vec![]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::Mcp {
                        server: SafeText::new("srv", "docs").unwrap(),
                        tool: SafeText::new("tool", "search").unwrap(),
                        display_title: Some(
                            SafeText::new("title", "Read-only docs search").unwrap(),
                        ),
                        read_only: true,
                    })),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "tool-switch-mode",
            NormalizedPayload::ToolCall {
                category: ToolCategory::SwitchMode,
                label: SafeText::new("label", "Exit plan mode").unwrap(),
                input_summary: None,
                output_summary: None,
                locations: locs(vec![]),
                command_activity: CommandActivity::default(),
                execution: ToolExecution {
                    detail: Some(Box::new(ToolDetail::SwitchMode {
                        mode_id: Some(SafeText::new("id", "code").unwrap()),
                        mode_label: Some(SafeText::new("lbl", "Code").unwrap()),
                        plan_markdown: Some(SafeText::new("md", &long_plan_md).unwrap()),
                    })),
                    ..ToolExecution::default()
                },
            },
            Some(ToolState::Completed),
        ),
        (
            "collab-meta",
            NormalizedPayload::Collaboration {
                label: SafeText::new("lbl", "Notes reader").unwrap(),
                message: Some(SafeText::new("msg", "Inspecting notes").unwrap()),
                receiver_labels: BoundedVec::new("recv", vec![]).unwrap(),
                operation: Some(SafeText::new("op", "spawn").unwrap()),
                agent_key: Some(SafeText::new("ak", "agent-1").unwrap()),
                agent_keys: BoundedVec::new("aks", vec![]).unwrap(),
                agent_states: BoundedVec::new("states", vec![]).unwrap(),
                model: Some(SafeText::new("m", "gpt-6.3-astra").unwrap()),
                reasoning_effort: Some(SafeText::new("e", "high").unwrap()),
            },
            None,
        ),
        (
            "err-auth-expired",
            NormalizedPayload::Error {
                kind: Some(ErrorKind::Notice),
                code: SafeText::new("code", "oauth_expired").unwrap(),
                message: SafeText::new("msg", "Token expired").unwrap(),
                retryable: false,
                reason: Some(ErrorReason::AuthExpired(AuthExpired {
                    harness_display_name: Some(SafeText::new("h", "Pi").unwrap()),
                    provider: Some(SafeText::new("p", "Anthropic").unwrap()),
                })),
            },
            None,
        ),
    ];

    for (idx, (ext_id, payload, tool_state)) in fixtures.into_iter().enumerate() {
        let json = serde_json::to_string(&payload).unwrap();
        apply_item_ingress(
            &mut conn,
            ItemIngressCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                runtime_epoch,
                external_item_id: ExternalId::new("ext", ext_id).unwrap(),
                activity_id: None,
                payload,
                payload_digest: sha256_hex(&json),
                lifecycle: ItemLifecycle::Completed,
                tool_state,
                now_millis: 10 + idx as i64,
                encoded_payload: None,
            },
        )
        .unwrap();
    }

    let page = load_chat_page(&conn, project_id, chat_id, None).unwrap();
    let items = page.turns.as_slice()[0].items.as_slice();
    assert_eq!(items.len(), 15);

    assert!(matches!(
        &items[0].content,
        ItemContent::Text { text, phase: None, .. } if text.as_str() == "Legacy v40 text"
    ));
    assert!(matches!(
        &items[1].content,
        ItemContent::Text {
            phase: Some(TextPhase::Commentary),
            ..
        }
    ));
    assert!(matches!(
        &items[2].content,
        ItemContent::ThoughtSummary { summary, duration_ms: Some(4_200), estimated_tokens: Some(380) }
            if summary.as_str().is_empty()
    ));
    assert!(matches!(
        &items[3].content,
        ItemContent::Plan { markdown: Some(md), .. } if md.as_str() == long_plan_md
    ));
    assert!(matches!(
        &items[4].content,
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
        &items[5].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Create {
                additions: Some(12),
                deletions: Some(0),
                diff_item_id: Some(did),
                preview_hunk: Some(hunk),
                ..
            },
            ..
        } if did.as_str() == "diff-1" && hunk.as_str() == "+fn main() {}"
    ));
    assert!(matches!(
        &items[6].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::List {
                entry_count: Some(7),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &items[7].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Search { query_summary, match_count: Some(3), truncated: true, .. },
            ..
        } if query_summary.as_str() == "fn main"
    ));
    assert!(matches!(
        &items[8].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Execute { display_command: Some(cmd), exit_code: Some(0), summary: Some(sum), .. },
            ..
        } if cmd.as_str() == "git status" && sum.as_str() == "git status"
    ));
    assert!(matches!(
        &items[9].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::WebSearch { query: Some(q), sources, .. },
            ..
        } if q.as_str() == "rust gpui" && sources.as_slice().len() == 1 && sources.as_slice()[0].domain.as_str() == "gpui.rs"
    ));
    assert!(matches!(
        &items[10].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Fetch { url: Some(u), title: Some(t), content_type: Some(ct), summary: Some(s), .. },
            ..
        } if u.as_str() == "https://gpui.rs" && t.as_str() == "GPUI" && ct.as_str() == "text/html" && s.as_str() == "GPUI overview"
    ));
    assert!(matches!(
        &items[11].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::Mcp {
                server_label,
                tool_label,
                display_title: Some(dt),
                read_only: true,
                arguments_summary: Some(args),
                result_summary: Some(res),
                ..
            },
            ..
        } if server_label.as_str() == "docs"
            && tool_label.as_str() == "search"
            && dt.as_str() == "Read-only docs search"
            && args.as_str() == r#"{"q":"gpui"}"#
            && res.as_str() == "3 hits"
    ));
    assert!(matches!(
        &items[12].content,
        ItemContent::ToolCall {
            presentation: ToolPresentation::SwitchMode {
                mode_id: Some(id),
                mode_label: Some(lbl),
                plan_markdown: Some(md),
                ..
            },
            ..
        } if id.as_str() == "code" && lbl.as_str() == "Code" && md.as_str() == long_plan_md
    ));
    assert!(matches!(
        &items[13].content,
        ItemContent::Collaboration {
            model: Some(m),
            reasoning_effort: Some(e),
            ..
        } if m.as_str() == "gpt-6.3-astra" && e.as_str() == "high"
    ));
    assert!(matches!(
        &items[14].content,
        ItemContent::Error {
            reason: Some(ErrorReason::AuthExpired(auth)),
            ..
        } if auth.harness_display_name.as_ref().map(|s| s.as_str()) == Some("Pi")
            && auth.provider.as_ref().map(|s| s.as_str()) == Some("Anthropic")
    ));
}

//! PAR-01 foundation contract tests:
//! 1. Protocol serde round-trip + forward-compat `ToolDetail::Unknown` + `ToolCategory::{Create, List}`.
//! 2. Lossless SQLite v40 persist -> `load_chat_page` projection for real-shaped v40 legacy rows
//!    (`text`, >512 B `plan`, `collaboration`, `toolCall`, `thoughtSummary`, `error`) and all new PAR-01
//!    payloads without copying command/input text into output summaries.

use std::path::Path;

use rusqlite::params;
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectionRevision, RuntimeEpoch, SafeText, SageChatId, SageProjectId,
        SageRootId, SageTurnId,
    },
    intent::{
        AuthExpired, BindingId, ErrorReason, ExternalId, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef, TextPhase, ToolCategory, ToolDetail, ToolExecution,
    },
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, ItemContent, ItemIngressCommand,
    StartSessionCommand, ToolPresentation, activate_session, apply_item_ingress,
    complete_activation, insert_chat_records, insert_project_row, load_chat_page,
    open_migrated_database, seed_empty_project, start_session,
};

fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

fn dec(json: &str) -> NormalizedPayload {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("invalid fixture payload {json}: {e}"))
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
    let future_exec: ToolExecution = serde_json::from_str(
        r#"{"detail":{"detailKind":"futureToolKind","extra":42},"exitCode":0}"#,
    )
    .expect("future detailKind decodes leniently");
    assert_eq!(future_exec.detail.as_deref(), Some(&ToolDetail::Unknown));
    assert_eq!(future_exec.exit_code, Some(0));

    let auth_err = NormalizedPayload::Error {
        kind: None,
        code: SafeText::new("c", "auth_expired").unwrap(),
        message: SafeText::new("m", "OAuth token expired").unwrap(),
        retryable: false,
        reason: Some(ErrorReason::AuthExpired(AuthExpired {
            harness_display_name: Some(SafeText::new("h", "Pi").unwrap()),
            provider: Some(SafeText::new("p", "Anthropic").unwrap()),
        })),
    };
    assert_eq!(
        serde_json::from_str::<NormalizedPayload>(&serde_json::to_string(&auth_err).unwrap())
            .unwrap(),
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

    let (project_id, root_id, chat_id, turn_id) = (
        SageProjectId::parse("proj-par01").unwrap(),
        SageRootId::parse("root-par01").unwrap(),
        SageChatId::parse("chat-par01").unwrap(),
        SageTurnId::parse("turn-par01").unwrap(),
    );
    let runtime_epoch = RuntimeEpoch::new(1).unwrap();
    let hex64 = "a".repeat(64);

    {
        let tx = conn.transaction().unwrap();
        insert_project_row(&tx, project_id.as_str(), "Demo", 1).unwrap();
        seed_empty_project(&tx, project_id.as_str(), None, 1).unwrap();
        tx.execute(
            "INSERT INTO project_roots(id, project_id, absolute_path, canonical_key, ordinal) VALUES(?1, ?2, 'D:\\repo', 'd:/repo', 0)",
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

    let caps: sage_acp_protocol::intent::CapabilitySnapshotV1 = serde_json::from_str(
        r#"{"schemaVersion":1,"protocolVersion":"1","newSession":true,"resumeSession":true,"loadSession":false,"closeSession":false,"prompt":true,"cancel":true,"activeTurnSteer":false,"childConversationProjection":true,"childTranscriptRead":true,"collaborationEventProjection":true,"multiRootExtensionSchemaId":null,"modelCount":1,"configCount":0}"#,
    )
    .unwrap();
    let session_id = start_session(
        &mut conn,
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::new(0).unwrap(),
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("b", "codex-app-server").unwrap(),
            binding_digest: hex64.clone(),
            harness_version: Some(SafeText::new("v", "1.0.0").unwrap()),
            model_id: None,
            now_millis: 2,
        },
    )
    .unwrap()
    .session_id;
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
            external_session_id: ExternalId::new("e", "ext-sess-1").unwrap(),
            capabilities_json: serde_json::to_string(&caps).unwrap(),
            now_millis: 4,
        },
    )
    .unwrap();
    conn.execute(
        "INSERT INTO turns(id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id, state, delivery_state, revision, created_at, updated_at, terminal_at) VALUES(?1, ?2, ?3, ?4, 1, 0, ?5, 'running', 'correlated', 1, 5, 20, NULL)",
        params![turn_id.as_str(), project_id.as_str(), chat_id.as_str(), session_id.as_str(), ClientIntentId::new().as_str()],
    )
    .unwrap();

    // 1. Real-shaped legacy v40 rows inserted directly into SQLite (no new PAR-01 fields).
    let long_plan_md = format!("# Full Plan\n\n{}", "Step detail line.\n".repeat(48));
    assert!(long_plan_md.len() > 512);
    let legacy_plan_json =
        serde_json::json!({"kind":"plan","payload":{"summary":long_plan_md}}).to_string();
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
        let d = dec(json);
        assert_eq!(dec(&serde_json::to_string(&d).unwrap()), d);
        conn.execute(
            "INSERT INTO items(id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, origin, activity_id, kind, lifecycle, tool_state, external_item_id, payload_json, payload_bytes, payload_digest, revision, created_at, updated_at, terminal_at) VALUES(?1, ?2, ?3, ?4, ?5, 1, ?6, 'primary', NULL, ?7, 'completed', ?8, ?1, ?9, ?10, ?11, 1, 5, 5, 5)",
            params![id, project_id.as_str(), chat_id.as_str(), session_id.as_str(), turn_id.as_str(), idx as i64, kind, ts, json, json.len() as i64, sha256_hex(json)],
        )
        .unwrap();
    }

    // 2. New PAR-01 payloads persisted via real item ingress.
    let loc_j =
        r#"{"kind":"resource","resource":{"rootId":"root-par01","relativePath":"src/main.rs"}}"#;
    let old_j =
        r#"{"kind":"resource","resource":{"rootId":"root-par01","relativePath":"src/old.rs"}}"#;
    let lib_j =
        r#"{"kind":"resource","resource":{"rootId":"root-par01","relativePath":"src/lib.rs"}}"#;
    let old_loc = SafeResourceLocation::Resource {
        resource: SafeResourceRef::new(root_id, "src/old.rs").unwrap(),
    };
    let mk_edit = |lbl: &str, out: Option<&str>| {
        dec(&serde_json::json!({"kind":"toolCall","payload":{"category":"edit","label":lbl,"outputSummary":out,"locations":[serde_json::from_str::<serde_json::Value>(lib_j).unwrap()]}}).to_string())
    };
    let mk_diff = |sum: &str, add: u64, del: u64| {
        dec(&serde_json::json!({"kind":"fileChangeDiff","payload":{"resource":serde_json::from_str::<serde_json::Value>(lib_j).unwrap(),"summary":sum,"additions":add,"deletions":del,"operation":"updated","truncated":false}}).to_string())
    };
    let mode_j = serde_json::json!({"kind":"toolCall","payload":{"category":"switchMode","label":"Switch","locations":[],"execution":{"detail":{"detailKind":"switchMode","modeId":"plan","modeLabel":"Plan","planMarkdown":long_plan_md}}}}).to_string();
    let fixtures: Vec<(&str, NormalizedPayload, Option<ToolState>)> = vec![
        (
            "text-commentary",
            dec(r#"{"kind":"text","payload":{"text":"Checking repo","phase":"commentary"}}"#),
            None,
        ),
        (
            "thought-encrypted",
            dec(
                r#"{"kind":"thoughtSummary","payload":{"summary":"","durationMs":4200,"estimatedTokens":380}}"#,
            ),
            None,
        ),
        (
            "tool-read",
            dec(&format!(
                r#"{{"kind":"toolCall","payload":{{"category":"read","label":"Read src/main.rs","locations":[{loc_j}],"execution":{{"detail":{{"detailKind":"read","lineStart":10,"lineEnd":42}}}}}}}}"#
            )),
            Some(ToolState::Completed),
        ),
        (
            "tool-create",
            dec(&format!(
                r#"{{"kind":"toolCall","payload":{{"category":"create","label":"Created src/main.rs","locations":[{loc_j}],"execution":{{"detail":{{"detailKind":"fileChange","operation":"created","additions":12,"deletions":0,"previewHunk":"+fn main() {{}}"}}}}}}}}"#
            )),
            Some(ToolState::Completed),
        ),
        (
            "tool-move",
            dec(&format!(
                r#"{{"kind":"toolCall","payload":{{"category":"move","label":"Moved src/old.rs to src/main.rs","locations":[{loc_j}],"execution":{{"detail":{{"detailKind":"fileChange","operation":"updated","originalResources":[{old_j}]}}}}}}}}"#
            )),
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
            dec(&format!(
                r#"{{"kind":"toolCall","payload":{{"category":"list","label":"Listed src","locations":[{loc_j}],"execution":{{"detail":{{"detailKind":"list","entryCount":7}}}}}}}}"#
            )),
            Some(ToolState::Completed),
        ),
        (
            "tool-search",
            dec(&format!(
                r#"{{"kind":"toolCall","payload":{{"category":"search","label":"Search fn main","locations":[{loc_j}],"execution":{{"detail":{{"detailKind":"search","query":"fn main","matchCount":3,"truncated":true}}}}}}}}"#
            )),
            Some(ToolState::Completed),
        ),
        (
            "tool-exec",
            dec(
                r#"{"kind":"toolCall","payload":{"category":"execute","label":"powershell -Command git status","inputSummary":"git status","outputSummary":"On branch main","locations":[],"execution":{"exitCode":0,"detail":{"detailKind":"execute","displayCommand":"git status"}}}}"#,
            ),
            Some(ToolState::Completed),
        ),
        (
            "tool-web-search",
            dec(
                r#"{"kind":"toolCall","payload":{"category":"webSearch","label":"Web search","inputSummary":"mermaid","locations":[],"execution":{"detail":{"detailKind":"webSearch","query":"mermaid","sources":[{"title":"Mermaid","url":"https://mermaid.js.org","domain":"mermaid.js.org"}]}}}}"#,
            ),
            Some(ToolState::Completed),
        ),
        (
            "tool-fetch-running",
            dec(
                r#"{"kind":"toolCall","payload":{"category":"fetch","label":"WebFetch","inputSummary":"https://example.com","locations":[],"execution":{"detail":{"detailKind":"webFetch","url":"https://example.com","title":"Example","contentType":"text/html"}}}}"#,
            ),
            Some(ToolState::InProgress),
        ),
        (
            "tool-mcp",
            dec(
                r#"{"kind":"toolCall","payload":{"category":"mcp","label":"desktop_version","inputSummary":"{}","outputSummary":"1.3.1","locations":[],"execution":{"detail":{"detailKind":"mcp","server":"agent-desktop","tool":"desktop_version","displayTitle":"Version","readOnly":true}}}}"#,
            ),
            Some(ToolState::Completed),
        ),
        ("tool-mode", dec(&mode_j), Some(ToolState::Completed)),
        (
            "error-auth",
            dec(
                r#"{"kind":"error","payload":{"code":"auth_expired","message":"Expired","retryable":false,"reason":{"reasonKind":"authExpired","harnessDisplayName":"Pi","provider":"Anthropic"}}}"#,
            ),
            None,
        ),
    ];

    let ingress = |conn: &mut rusqlite::Connection,
                   key: &str,
                   payload: NormalizedPayload,
                   tool_state: Option<ToolState>,
                   now_millis: i64| {
        let json = serde_json::to_string(&payload).unwrap();
        let lifecycle = if tool_state.is_some_and(|s| !s.is_terminal()) {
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
                external_item_id: ExternalId::new("e", key).unwrap(),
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
    for (idx, (key, payload, ts)) in fixtures.into_iter().enumerate() {
        ingress(&mut conn, key, payload, ts, 10 + idx as i64);
    }

    let page = load_chat_page(&conn, project_id.clone(), chat_id.clone(), None).unwrap();
    let items = page.turns.as_slice()[0].items.as_slice();
    assert_eq!(items.len(), 27);
    let pres = |i: usize| -> (&ToolPresentation, Option<&str>, Option<&str>) {
        match &items[i].content {
            ItemContent::ToolCall {
                presentation,
                input_summary,
                output_summary,
            } => (
                presentation,
                input_summary.as_ref().map(SafeText::as_str),
                output_summary.as_ref().map(SafeText::as_str),
            ),
            other => panic!("expected ToolCall at {i}, got {other:?}"),
        }
    };

    // Every inserted legacy v40 row decodes losslessly in order.
    assert!(
        matches!(&items[0].content, ItemContent::Text { text, phase: None, .. } if text.as_str() == "Legacy v40 text")
    );
    assert!(
        matches!(&items[1].content, ItemContent::Plan { markdown: Some(md), .. } if md.as_str().len() > 512 && md.as_str() == long_plan_md)
    );
    assert!(
        matches!(&items[2].content, ItemContent::Collaboration { model: Some(m), reasoning_effort: Some(r), .. } if m.as_str() == "gpt-6.3-astra" && r.as_str() == "high")
    );
    assert!(matches!(
        pres(3),
        (
            ToolPresentation::Execute {
                display_command: None,
                exit_code: Some(0),
                ..
            },
            Some("git status"),
            Some("M src/lib.rs")
        )
    ));
    assert!(
        matches!(&items[4].content, ItemContent::ThoughtSummary { summary, duration_ms: None, estimated_tokens: None } if summary.as_str() == "pondering")
    );
    assert!(
        matches!(&items[5].content, ItemContent::Error { code, message, reason: None, .. } if code.as_str() == "provider" && message.as_str() == "oops")
    );

    // New PAR-01 rows project losslessly in exact order without copying input into output.
    assert!(matches!(
        &items[6].content,
        ItemContent::Text {
            phase: Some(TextPhase::Commentary),
            ..
        }
    ));
    assert!(
        matches!(&items[7].content, ItemContent::ThoughtSummary { summary, duration_ms: Some(4_200), estimated_tokens: Some(380) } if summary.as_str().is_empty())
    );
    assert!(matches!(
        pres(8).0,
        ToolPresentation::Read {
            line_start: Some(10),
            line_end: Some(42),
            ..
        }
    ));
    assert!(
        matches!(pres(9).0, ToolPresentation::Create { additions: Some(12), deletions: Some(0), preview_hunk: Some(h), .. } if h.as_str() == "+fn main() {}")
    );
    assert!(
        matches!(pres(10).0, ToolPresentation::Move { original_resources, .. } if original_resources.as_slice() == std::slice::from_ref(&old_loc))
    );
    assert_eq!(items[11].tool_state, Some(ToolState::Failed));
    assert!(
        matches!(pres(12).0, ToolPresentation::Edit { label, .. } if label.as_str() == "Edited src/lib.rs")
    );
    for (idx, a, d) in [
        (11, None, None),
        (12, Some(8), Some(3)),
        (15, Some(4), Some(1)),
        (17, Some(2), Some(0)),
    ] {
        assert!(
            matches!(pres(idx).0, ToolPresentation::Edit { additions, deletions, .. } if (*additions, *deletions) == (a, d))
        );
    }
    for idx in [13, 14, 16, 18] {
        assert!(matches!(
            &items[idx].content,
            ItemContent::FileChangeDiff { .. }
        ));
    }
    assert!(matches!(
        pres(19).0,
        ToolPresentation::List {
            entry_count: Some(7),
            ..
        }
    ));
    assert!(
        matches!(pres(20).0, ToolPresentation::Search { query_summary, match_count: Some(3), truncated: true, .. } if query_summary.as_str() == "fn main")
    );
    assert!(
        matches!(pres(21), (ToolPresentation::Execute { display_command: Some(c), exit_code: Some(0), .. }, _, Some("On branch main")) if c.as_str() == "git status")
    );
    assert!(
        matches!(pres(22).0, ToolPresentation::WebSearch { query: Some(q), sources, .. } if q.as_str() == "mermaid" && sources.as_slice().len() == 1 && sources.as_slice()[0].domain.as_str() == "mermaid.js.org")
    );
    assert!(
        matches!(pres(23), (ToolPresentation::Fetch { url: Some(u), title: Some(t), content_type: Some(ct), .. }, _, None) if u.as_str() == "https://example.com" && t.as_str() == "Example" && ct.as_str() == "text/html")
    );
    assert!(
        matches!(pres(24), (ToolPresentation::Mcp { server_label, tool_label, display_title: Some(dt), read_only: true, .. }, Some("{}"), Some("1.3.1")) if server_label.as_str() == "agent-desktop" && tool_label.as_str() == "desktop_version" && dt.as_str() == "Version")
    );
    assert!(
        matches!(pres(25).0, ToolPresentation::SwitchMode { mode_id: Some(m), mode_label: Some(ml), plan_markdown: Some(pm), .. } if m.as_str() == "plan" && ml.as_str() == "Plan" && pm.as_str() == long_plan_md)
    );
    assert!(
        matches!(&items[26].content, ItemContent::Error { reason: Some(ErrorReason::AuthExpired(a)), .. } if a.harness_display_name.as_ref().map(SafeText::as_str) == Some("Pi") && a.provider.as_ref().map(SafeText::as_str) == Some("Anthropic"))
    );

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
        ingress(
            &mut conn,
            &format!("pad-{i}"),
            dec(&format!(
                r#"{{"kind":"text","payload":{{"text":"pad {i}"}}}}"#
            )),
            None,
            100 + i,
        );
    }
    let newer_page = load_chat_page(&conn, project_id.clone(), chat_id.clone(), None).unwrap();
    let older_page = load_chat_page(
        &conn,
        project_id.clone(),
        chat_id.clone(),
        newer_page.next_cursor,
    )
    .unwrap();
    assert!(matches!(
        &older_page.turns.as_slice()[0].items.as_slice().last().unwrap().content,
        ItemContent::ToolCall { presentation: ToolPresentation::Edit { label, additions: Some(9), deletions: Some(4), .. }, .. }
            if label.as_str() == "Boundary edit"
    ));

    // BB3 + BB13: `is_plan_approval` and `user_deny_note` persist across SQLite reload
    // separately from harness-authored `reason`.
    let perm_json = r#"{"kind":"permissionRequest","payload":{"category":"switchMode","summary":"Exit plan mode","reason":"Harness rationale","isPlanApproval":true,"alwaysAllowScopes":[],"acceptsDenyReason":true}}"#;
    let _ = dec(perm_json);
    let perm_digest = sha256_hex(perm_json);
    let req_id = sage_acp_protocol::contract::SageServerRequestId::parse("req-plan-bb3").unwrap();
    let ord: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(ordinal),-1)+1 FROM items WHERE turn_id=?1",
            [turn_id.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at) VALUES('item-perm-bb3',?1,?2,?3,?4,1,?5,'primary',NULL,'permissionRequest','started','waitingForApproval','item-perm-bb3',?6,?7,?8,0,400,400,NULL)",
        params![project_id.as_str(), chat_id.as_str(), session_id.as_str(), turn_id.as_str(), ord, perm_json, perm_json.len() as i64, perm_digest],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,normalized_payload_json,revision,created_at,updated_at,resolved_at) VALUES(?1,?2,?3,?4,?5,1,?6,'item-perm-bb3','permission',1,?7,'asked',?8,0,400,400,NULL)",
        params![req_id.as_str(), project_id.as_str(), chat_id.as_str(), session_id.as_str(), turn_id.as_str(), hex64.as_str(), perm_digest, perm_json],
    )
    .unwrap();
    sage_acp_store::apply_request_state(
        &mut conn,
        sage_acp_store::RequestStateCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            request_id: req_id,
            state: sage_acp_protocol::lifecycle::ServerRequestState::DeclinePending,
            kept_answers: None,
            user_deny_note: Some(SafeText::new("userDenyNote", "Keep it modular").unwrap()),
            now_millis: 401,
        },
    )
    .unwrap();
    let bb3_page = load_chat_page(&conn, project_id.clone(), chat_id.clone(), None).unwrap();
    let bb3_perm = bb3_page.turns.as_slice()[0]
        .items
        .as_slice()
        .iter()
        .find(|it| {
            matches!(
                &it.content,
                ItemContent::PermissionRequest {
                    is_plan_approval: true,
                    ..
                }
            )
        })
        .expect("BB3 persisted permission item");
    assert!(
        matches!(
            &bb3_perm.content,
            ItemContent::PermissionRequest {
                is_plan_approval: true,
                reason: Some(r),
                user_deny_note: Some(note),
                ..
            } if r.as_str() == "Harness rationale" && note.as_str() == "Keep it modular"
        ),
        "BB3/BB13: SQLite reload must preserve is_plan_approval and keep user_deny_note distinct from reason: {:?}",
        bb3_perm.content
    );

    // CC1 + CC2: inclusive fork semantics. Forking from the latest completed turn sends no
    // `beforeTurnId` target (None) and records inclusive history (`load_fork_history` includes T1);
    // forking from earlier T1 in a 2-turn chat targets T2 (cutting before T2, keeping T1).
    let mut fork_caps = caps.clone();
    fork_caps.rewind.fork_at = true;
    fork_caps.rewind.targets = sage_acp_protocol::intent::RewindTargets::AnyUserMessage;
    conn.execute(
        "UPDATE agent_sessions SET capabilities_json=?1 WHERE id=?2",
        params![
            serde_json::to_string(&fork_caps).unwrap(),
            session_id.as_str()
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE turns SET state='completed', terminal_at=500 WHERE id=?1",
        [turn_id.as_str()],
    )
    .unwrap();
    {
        let tx = conn.transaction().unwrap();
        sage_acp_store::record_native_turn(
            &tx,
            &sage_acp_store::AdapterStoreOwner {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                runtime_epoch,
                binding_digest: hex64.clone(),
                external_session_id: ExternalId::new("e", "ext-sess-1").unwrap(),
            },
            &ExternalId::new("n", "native-t1").unwrap(),
            500,
        )
        .unwrap();
        tx.commit().unwrap();
    }
    drop(conn);
    let fork_src_1 = sage_acp_store::fork_source(&db, &project_id, &chat_id, &turn_id).unwrap();
    assert!(
        fork_src_1.target.is_none(),
        "CC1/CC2: forking from latest completed turn must not cut before itself"
    );
    let child1 = SageChatId::parse("chat-fork-1").unwrap();
    let mut conn = db.write_connection().unwrap();
    {
        let tx = conn.transaction().unwrap();
        insert_chat_records(
            &tx,
            project_id.as_str(),
            child1.as_str(),
            "Forked 1",
            "{}",
            505,
        )
        .unwrap();
        sage_acp_store::install_fork(
            &tx,
            &fork_src_1,
            &child1,
            &ExternalId::new("e", "ext-fork-1").unwrap(),
            510,
        )
        .unwrap();
        tx.commit().unwrap();
    }
    drop(conn);
    let inherited1 = sage_acp_store::load_fork_history(
        &db,
        project_id.clone(),
        chat_id.clone(),
        child1.clone(),
        None,
    )
    .unwrap();
    assert_eq!(
        inherited1.turns.as_slice().len(),
        1,
        "CC1: child forked from turn 1 must inherit turn 1 inclusively"
    );
    // P2-1 & P2-3: durable lineage query, single-query ancestor resolution, and cold rebind.
    let lineage = sage_acp_store::fork_lineage_for_child(&db, &project_id, &child1)
        .unwrap()
        .expect("P2-1: durable chat_lineage row must exist for forked child");
    assert_eq!(lineage.parent_chat_id, chat_id);
    assert_eq!(lineage.source_session_id, session_id);
    assert_eq!(lineage.source_turn_id, turn_id);
    assert_eq!(
        sage_acp_store::resolve_fork_lineage_chat(&db, &project_id, &child1, &turn_id).unwrap(),
        Some((chat_id.clone(), session_id.clone())),
        "P2-3: resolve_fork_lineage_chat finds parent owner without loading chat pages"
    );
    let child_page =
        sage_acp_store::load_chat_page(&db.connection(), project_id.clone(), child1.clone(), None)
            .unwrap();
    let child_sid = child_page.current_session_id.expect("child head session");
    // P3-1 / v41: rebinding an unstarted cold forked child updates external_session_id in place
    // so 40 consecutive restarts never consume SESSIONS_PER_CHAT = 32 capacity.
    for n in 1..=40 {
        let ext = ExternalId::new("e", format!("ext-fork-reborn-{n}")).unwrap();
        let rebound_sid = sage_acp_store::rebind_fork_external_session(
            &db,
            &project_id,
            &child1,
            &child_sid,
            &ext,
            515 + n,
        )
        .expect(
            "P3-1: v41 rebind updates unstarted cold fork in place without hitting 32-session cap",
        );
        assert_eq!(rebound_sid, child_sid);
    }
    let session_count: i64 = db
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_sessions WHERE chat_id=?1",
            [child1.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        session_count, 1,
        "P3-1: 40 rebinds must stay on 1 session row"
    );
    let rebound_ext: String = db
        .connection()
        .query_row(
            "SELECT external_session_id FROM agent_sessions WHERE id=?1",
            [child_sid.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rebound_ext, "ext-fork-reborn-40");
    // Non-fork sessions must still reject external_session_id mutation under the v41 trigger.
    let non_fork_mut = db.write_connection().unwrap().execute(
        "UPDATE agent_sessions SET external_session_id='illegal-overwrite' WHERE id=?1",
        [session_id.as_str()],
    );
    assert!(
        non_fork_mut.is_err(),
        "P3-1/v41: non-fork session external_session_id must remain immutable"
    );
    assert!(sage_acp_store::chat_exists(&db, chat_id.as_str()).unwrap());
    assert!(!sage_acp_store::chat_exists(&db, "chat-does-not-exist").unwrap());

    let turn2_id = SageTurnId::parse("turn-par01-2").unwrap();
    let mut conn = db.write_connection().unwrap();
    conn.execute(
        "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at) VALUES(?1,?2,?3,?4,1,1,?5,'completed','correlated',1,520,530,530)",
        params![turn2_id.as_str(), project_id.as_str(), chat_id.as_str(), session_id.as_str(), ClientIntentId::new().as_str()],
    )
    .unwrap();
    {
        let tx = conn.transaction().unwrap();
        sage_acp_store::record_native_turn(
            &tx,
            &sage_acp_store::AdapterStoreOwner {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                turn_id: turn2_id.clone(),
                runtime_epoch,
                binding_digest: hex64.clone(),
                external_session_id: ExternalId::new("e", "ext-sess-1").unwrap(),
            },
            &ExternalId::new("n", "native-t2").unwrap(),
            530,
        )
        .unwrap();
        tx.commit().unwrap();
    }
    drop(conn);
    let fork_src_earlier =
        sage_acp_store::fork_source(&db, &project_id, &chat_id, &turn_id).unwrap();
    assert_eq!(
        fork_src_earlier
            .target
            .as_ref()
            .and_then(|t| t.native_turn_id.as_ref())
            .map(|id| id.as_str()),
        Some("native-t2"),
        "CC1: exclusive target points to T2 so T1 stays included in the fork"
    );
    assert_eq!(
        fork_src_earlier
            .target
            .as_ref()
            .and_then(|t| t.inclusive_native_turn_id.as_ref())
            .map(|id| id.as_str()),
        Some("native-t1"),
        "P3-1: inclusive target points to T1 itself so Codex lastTurnId has zero off-by-one"
    );

    sage_acp_store::record_turn_undone(
        &db,
        &sage_acp_store::TurnUndoneCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch,
            turn_id: turn2_id.clone(),
            rewind_turns: vec![turn2_id.clone()],
            harness_reverted: false,
            cut_at: Some(uuid::Uuid::new_v4().to_string()),
            now_millis: 540,
        },
    )
    .unwrap();
    let after_undo = sage_acp_store::fork_source(&db, &project_id, &chat_id, &turn_id)
        .expect("a chat can be forked right after an undo");
    assert_eq!(
        after_undo.target.map(|target| target.turn_id),
        Some(turn2_id),
        "the fork leaves the undone turn out"
    );
}

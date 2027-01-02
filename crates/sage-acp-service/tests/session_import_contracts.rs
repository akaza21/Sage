//! Black-box contract tests for multi-harness session import:
//! 1. Offline discovery & active-branch parsing for Claude Code, Codex, and Pi.
//! 2. Pure-Rust Git worktree folding and project resolution.
//! 3. End-to-end materialization, active-tab preservation, Done+Read default,
//!    FTS5 search catch-up, dedup + purge tombstone (`include_deleted`), and 80% headroom.
//! 4. Contained ephemeral Antigravity `agy acp` `session/list` + `session/load` runner.

use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_service::{
    AcpService, BindingRegistry, ServiceHostConfig,
    import_parsers::{
        claude::{discover_claude_sessions, parse_claude_session},
        codex::{discover_codex_sessions, parse_codex_session},
        pi::{discover_pi_sessions, parse_pi_session},
        worktree::{ResolvedImportProject, fold_worktree_to_main_checkout, resolve_import_project},
    },
};

struct NoopSink;
impl sage_acp_runtime::NotificationSink for NoopSink {
    fn publish<'a>(
        &'a self,
        _event: sage_acp_core::ProjectionChangedV1,
    ) -> sage_acp_runtime::NotificationSinkFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}
use sage_acp_store::{ImportHeadroomState, ItemContent, test_database::open_database};
use sage_domain::chat::ChatLifecycleRequest;
use sage_test_support::temp_dir::TestTempDir;
use sage_workbench_store::{
    ArchivedChatDeleteStore as _, ChatArchiveStore as _, ImportChatStore as _,
    ProjectChatSearchRequest, ProjectCreateStore as _, ProjectRegistryStore as _, SettingsStore,
    WorkbenchStore as _, catchup_project_chat_search_to_completion, search_project_chats,
};

#[test]
fn offline_parsers_reconstruct_active_branches_tools_and_native_turn_targets() {
    let temp = TestTempDir::new("sage-import-parsers");
    let cancel = AtomicBool::new(false);

    // 1. Claude Code: skips sidecar/non-UUID, walks parentUuid active branch, folds tool_result.
    let claude_root = temp.path().join("claude");
    let claude_proj = claude_root.join("projects").join("demo");
    fs::create_dir_all(&claude_proj).unwrap();
    let sid = "11111111-1111-4111-8111-111111111111";
    fs::write(claude_proj.join("agent-sidecar.jsonl"), "{}\n").unwrap();
    fs::write(claude_proj.join("not-a-uuid.jsonl"), "{}\n").unwrap();
    let claude_file = claude_proj.join(format!("{sid}.jsonl"));
    let claude_lines = [
        format!(r#"{{"type":"custom-title","customTitle":"Claude Fix","sessionId":"{sid}"}}"#),
        format!(
            r#"{{"type":"user","uuid":"u1","parentUuid":null,"sessionId":"{sid}","cwd":"/repo/demo","version":"2.1.0","timestamp":"2026-12-01T10:00:00Z","message":{{"role":"user","content":"Check Cargo.toml"}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","uuid":"a1-abandoned","parentUuid":"u1","sessionId":"{sid}","timestamp":"2026-12-01T10:00:02Z","message":{{"role":"assistant","content":[{{"type":"text","text":"Abandoned branch"}}]}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"{sid}","timestamp":"2026-12-01T10:00:05Z","message":{{"role":"assistant","model":"claude-sonnet-4-6","content":[{{"type":"thinking","thinking":"Inspecting manifest"}},{{"type":"tool_use","id":"tu1","name":"Read","input":{{"path":"Cargo.toml"}}}}]}}}}"#
        ),
        format!(
            r#"{{"type":"user","uuid":"tr1","parentUuid":"a1","sessionId":"{sid}","timestamp":"2026-12-01T10:00:06Z","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"tu1","content":"[package] name = \"demo\""}}]}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","uuid":"a2","parentUuid":"tr1","sessionId":"{sid}","timestamp":"2026-12-01T10:00:08Z","message":{{"role":"assistant","model":"claude-sonnet-4-6","content":[{{"type":"text","text":"All good."}}]}}}}"#
        ),
        format!(
            r#"{{"type":"assistant","uuid":"side1","parentUuid":"a2","isSidechain":true,"sessionId":"{sid}","message":{{"role":"assistant","content":[{{"type":"text","text":"Sidechain noise"}}]}}}}"#
        ),
    ];
    fs::write(&claude_file, claude_lines.join("\n")).unwrap();
    let claude_found = discover_claude_sessions(&claude_root, &cancel);
    assert_eq!(claude_found.len(), 1);
    assert_eq!(claude_found[0].external_session_id, sid);
    let claude_parsed = parse_claude_session(&claude_file, sid).unwrap();
    assert_eq!(claude_parsed.title.as_deref(), Some("Claude Fix"));
    assert_eq!(claude_parsed.model_id.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(claude_parsed.turns.len(), 1);
    assert_eq!(claude_parsed.turns[0].native_turn_id.as_deref(), Some("u1"));
    assert_eq!(claude_parsed.turns[0].items.len(), 4);

    // 2. Codex: enriches from state_5.sqlite + session_index.jsonl, skips .jsonl.zst, dedups mirrored events.
    let codex_root = temp.path().join("codex");
    let codex_day = codex_root.join("sessions/2026/12/01");
    fs::create_dir_all(&codex_day).unwrap();
    let codex_id = "22222222-2222-4222-8222-222222222222";
    fs::write(
        codex_day.join("rollout-2026-12-01-compressed.jsonl.zst"),
        b"zstd",
    )
    .unwrap();
    fs::write(
        codex_root.join("session_index.jsonl"),
        format!(r#"{{"id":"{codex_id}","thread_name":"Codex Index Title","updated_at":"2026-12-01T11:05:00Z"}}"#),
    )
    .unwrap();
    {
        let conn = rusqlite::Connection::open(codex_root.join("state_5.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, updated_at INTEGER);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO threads VALUES (?1, 'SQLite Title', '/repo/codex', 1796123100)",
            [codex_id],
        )
        .unwrap();
    }
    let codex_file = codex_day.join(format!("rollout-2026-12-01T11-00-00-{codex_id}.jsonl"));
    let codex_lines = [
        format!(r#"{{"timestamp":"2026-12-01T11:00:00Z","type":"session_meta","payload":{{"id":"{codex_id}","cwd":"/repo/codex","cli_version":"0.45.0"}}}}"#),
        r#"{"timestamp":"2026-12-01T11:00:01Z","type":"turn_context","payload":{"model":"gpt-5.3-codex","turn_id":"turn-codex-1"}}"#.into(),
        r#"{"timestamp":"2026-12-01T11:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"Run tests"}}"#.into(),
        r#"{"timestamp":"2026-12-01T11:00:02Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Run tests"}]}}"#.into(),
        r#"{"timestamp":"2026-12-01T11:00:03Z","type":"response_item","payload":{"type":"function_call","call_id":"call_1","name":"shell","arguments":"cargo test"}}"#.into(),
        r#"{"timestamp":"2026-12-01T11:00:04Z","type":"response_item","payload":{"type":"function_call_output","call_id":"call_1","output":"ok"}}"#.into(),
        r#"{"timestamp":"2026-12-01T11:00:05Z","type":"event_msg","payload":{"type":"agent_message","message":"Tests passed."}}"#.into(),
        r#"{"timestamp":"2026-12-01T11:00:05Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Tests passed."}]}}"#.into(),
    ];
    fs::write(&codex_file, codex_lines.join("\n")).unwrap();
    let codex_disc = discover_codex_sessions(&codex_root, &cancel);
    assert_eq!(codex_disc.skipped_unsupported, 1);
    assert_eq!(codex_disc.sessions.len(), 1);
    assert_eq!(
        codex_disc.sessions[0].title_hint.as_deref(),
        Some("Codex Index Title")
    );
    let codex_parsed = parse_codex_session(
        &codex_file,
        codex_disc.sessions[0].title_hint.as_deref(),
        codex_disc.sessions[0].source_cwd.as_deref(),
    )
    .unwrap();
    assert_eq!(codex_parsed.turns.len(), 1);
    assert_eq!(
        codex_parsed.turns[0].native_turn_id.as_deref(),
        Some("turn-codex-1")
    );
    assert_eq!(codex_parsed.turns[0].items.len(), 3);

    // 3. Pi: walks active parentId branch and captures entryId for native fork.
    let pi_root = temp.path().join("pi");
    let pi_dir = pi_root.join("sessions/--repo-pi--");
    fs::create_dir_all(&pi_dir).unwrap();
    let pi_key = "2026-12-01T12-00-00-000Z_abc123";
    let pi_file = pi_dir.join(format!("{pi_key}.jsonl"));
    let pi_lines = [
        r#"{"type":"session","version":3,"id":"abc123","timestamp":"2026-12-01T12:00:00Z","cwd":"/repo/pi"}"#,
        r#"{"type":"session_info","id":"s0","parentId":null,"name":"Pi Refactor","timestamp":"2026-12-01T12:00:01Z"}"#,
        r#"{"type":"model_change","id":"m0","parentId":"s0","provider":"anthropic","modelId":"claude-sonnet-4-6","timestamp":"2026-12-01T12:00:02Z"}"#,
        r#"{"type":"message","id":"e-user-1","parentId":"m0","timestamp":"2026-12-01T12:00:03Z","message":{"role":"user","content":[{"type":"text","text":"List files"}]}}"#,
        r#"{"type":"message","id":"e-dead","parentId":"e-user-1","timestamp":"2026-12-01T12:00:04Z","message":{"role":"assistant","content":[{"type":"text","text":"Dead branch"}]}}"#,
        r#"{"type":"message","id":"e-asst-1","parentId":"e-user-1","timestamp":"2026-12-01T12:00:05Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"tc1","name":"ls","arguments":{"path":"."}},{"type":"text","text":"Done listing."}]}}"#,
        r#"{"type":"message","id":"e-res-1","parentId":"e-asst-1","timestamp":"2026-12-01T12:00:06Z","message":{"role":"toolResult","toolCallId":"tc1","content":[{"type":"text","text":"Cargo.toml"}]}}"#,
    ];
    fs::write(&pi_file, pi_lines.join("\n")).unwrap();
    let pi_found = discover_pi_sessions(&pi_root, &cancel);
    assert_eq!(pi_found.len(), 1);
    let pi_parsed = parse_pi_session(&pi_file, pi_key).unwrap();
    assert_eq!(pi_parsed.title.as_deref(), Some("Pi Refactor"));
    assert_eq!(
        pi_parsed.model_id.as_deref(),
        Some("anthropic/claude-sonnet-4-6")
    );
    assert_eq!(pi_parsed.turns.len(), 1);
    assert_eq!(
        pi_parsed.turns[0].native_turn_id.as_deref(),
        Some("e-user-1")
    );
    assert_eq!(pi_parsed.turns[0].items.len(), 3);
}

#[test]
fn pure_rust_worktree_folding_and_project_resolution_avoid_prefix_bleed() {
    let temp = TestTempDir::new_canonical("sage-import-worktree");
    let main_repo = temp.path().join("repo");
    let sibling_repo = temp.path().join("repo-other");
    let nested_sub = main_repo.join("crates/core");
    let linked_wt = temp.path().join("wt-feature");
    let wt_gitdir = main_repo.join(".git/worktrees/wt-feature");
    fs::create_dir_all(&nested_sub).unwrap();
    fs::create_dir_all(&sibling_repo).unwrap();
    fs::create_dir_all(&wt_gitdir).unwrap();
    fs::create_dir_all(&linked_wt).unwrap();
    fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();
    fs::write(
        linked_wt.join(".git"),
        format!("gitdir: {}\n", wt_gitdir.display()),
    )
    .unwrap();

    assert_eq!(
        fold_worktree_to_main_checkout(&linked_wt),
        Some(main_repo.clone())
    );
    assert_eq!(fold_worktree_to_main_checkout(&main_repo), None);

    let roots = vec![("proj-main".to_owned(), main_repo.clone())];
    assert_eq!(
        resolve_import_project(linked_wt.to_str(), &roots, false),
        ResolvedImportProject::Existing("proj-main".into())
    );
    assert_eq!(
        resolve_import_project(nested_sub.to_str(), &roots, false),
        ResolvedImportProject::Existing("proj-main".into())
    );
    assert_eq!(
        resolve_import_project(sibling_repo.to_str(), &roots, false),
        ResolvedImportProject::Unscoped
    );
    assert_eq!(
        resolve_import_project(sibling_repo.to_str(), &roots, true),
        ResolvedImportProject::CreateMissing(sibling_repo)
    );
}

#[test]
fn materialize_preserves_active_tab_marks_done_indexes_fts_dedups_tombstones_and_caps_headroom() {
    let temp = TestTempDir::new_canonical("sage-import-e2e");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let db = open_database(&temp.path().join("sage.db")).unwrap();
    let settings = SettingsStore::open(&temp.path().join("settings.db")).unwrap();
    let project = db.create_project_with_chat(&repo).unwrap();
    let before_layout = db.project_layout(&project.id).unwrap();
    let orig_active_tab = before_layout.active_tab_id.clone();

    // Parse a real Claude transcript and materialize it through AcpService.
    let claude_dir = temp.path().join("claude/projects/repo");
    fs::create_dir_all(&claude_dir).unwrap();
    let sid = "33333333-3333-4333-8333-333333333333";
    let file = claude_dir.join(format!("{sid}.jsonl"));
    fs::write(
        &file,
        format!(
            concat!(
                r#"{{"type":"user","uuid":"u-search","parentUuid":null,"sessionId":"{sid}","cwd":"{cwd}","timestamp":"2026-12-01T10:00:00Z","message":{{"role":"user","content":"Explain quantum_flamingo_token"}}}}"#,
                "\n",
                r#"{{"type":"assistant","uuid":"a-search","parentUuid":"u-search","sessionId":"{sid}","timestamp":"2026-12-01T10:00:05Z","message":{{"role":"assistant","content":[{{"type":"text","text":"The indigo_pelican_answer is 42."}}]}}}}"#
            ),
            sid = sid,
            cwd = repo.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let discovered = discover_claude_sessions(&temp.path().join("claude"), &AtomicBool::new(false))
        .pop()
        .unwrap();
    let parsed = parse_claude_session(&file, sid).unwrap();

    let service = AcpService::new_with_notification_sink_and_registry(
        db.clone(),
        Arc::new(NoopSink),
        Arc::new(BindingRegistry::default()),
        ServiceHostConfig::default(),
    )
    .unwrap();
    let (resolved_pid, chat_id, outcome) = service
        .materialize_imported_session(
            &settings,
            Some(&project.id),
            &discovered,
            parsed.clone(),
            false,
        )
        .unwrap();
    assert_eq!(resolved_pid, project.id);
    assert_eq!(outcome.turns_imported, 1);
    assert_eq!(outcome.items_imported, 2);

    // Active tab strip was never disturbed; imported chat is Done + Read.
    let after_layout = db.project_layout(&project.id).unwrap();
    assert_eq!(after_layout.active_tab_id, orig_active_tab);
    assert!(settings.done_chat_ids().unwrap().contains(&chat_id));
    assert!(
        settings
            .chat_read_marks()
            .unwrap()
            .marks
            .iter()
            .any(|m| m.chat_id == chat_id)
    );

    // Page decodes cleanly with conversation_target=true and real UserPrompt/Text items.
    let page = service
        .load_chat_page(
            SageProjectId::parse(project.id.clone()).unwrap(),
            SageChatId::parse(chat_id.clone()).unwrap(),
            None,
        )
        .unwrap();
    assert_eq!(page.turns.as_slice().len(), 1);
    assert!(page.turns.as_slice()[0].conversation_target);
    assert!(matches!(
        page.turns.as_slice()[0].items.as_slice()[0].content,
        ItemContent::UserPrompt { .. }
    ));

    // FTS5 catch-up indexes imported turns.
    catchup_project_chat_search_to_completion(&db, &project.id, 64, None).unwrap();
    let search = search_project_chats(
        &db,
        &ProjectChatSearchRequest {
            project_id: project.id.clone(),
            project_generation: 0,
            expected_transition_epoch: 0,
            query: "indigo_pelican_answer".into(),
        },
    )
    .unwrap();
    assert!(search.results.iter().any(|r| r.chat_id == chat_id));

    // Duplicate import is refused.
    assert!(
        db.is_import_session_held("claude-code-sdk", sid, false)
            .unwrap()
    );
    assert!(
        service
            .materialize_imported_session(
                &settings,
                Some(&project.id),
                &discovered,
                parsed.clone(),
                false
            )
            .is_err()
    );

    // Archive + permanent delete fires trg_acp_import_sources_chat_del -> purged=1 tombstone.
    db.archive_chat(&ChatLifecycleRequest {
        project_id: project.id.clone(),
        chat_id: chat_id.clone(),
        current_layout: after_layout,
    })
    .unwrap();
    db.delete_archived_chats(&project.id, &[chat_id.as_str()])
        .unwrap();
    let rec = db
        .lookup_import_source("claude-code-sdk", sid)
        .unwrap()
        .unwrap();
    assert!(rec.purged && rec.chat_id.is_none());
    assert!(
        db.is_import_session_held("claude-code-sdk", sid, false)
            .unwrap()
    );
    assert!(
        !db.is_import_session_held("claude-code-sdk", sid, true)
            .unwrap()
    );

    // Re-import succeeds with include_deleted=true and clears purged flag.
    let (_, re_chat, _) = service
        .materialize_imported_session(&settings, Some(&project.id), &discovered, parsed, true)
        .unwrap();
    let rec2 = db
        .lookup_import_source("claude-code-sdk", sid)
        .unwrap()
        .unwrap();
    assert!(!rec2.purged && rec2.chat_id.as_deref() == Some(re_chat.as_str()));

    // 80% per-project headroom ceiling blocks further imports for that project only.
    let raw_conn = rusqlite::Connection::open(temp.path().join("sage.db")).unwrap();
    raw_conn
        .execute(
            "UPDATE acp_project_usage SET chat_count = 819 WHERE project_id = ?1",
            [&project.id],
        )
        .unwrap();
    assert_eq!(
        db.check_import_headroom(Some(&project.id)).unwrap(),
        ImportHeadroomState::ProjectLimitReached
    );
    assert_eq!(
        db.check_import_headroom(None).unwrap(),
        ImportHeadroomState::Available
    );
    assert!(db.active_project_id().unwrap().as_deref() == Some(project.id.as_str()));
    service.shutdown_blocking().unwrap();
}

#[cfg(unix)]
#[test]
fn antigravity_ephemeral_runner_lists_loads_and_prefers_fork_cursor_over_message_id() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TestTempDir::new_canonical("sage-import-agy-runner");
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    let script = temp.path().join("fake-agy.sh");
    let body = format!(
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":1,"agentCapabilities":{{"loadSession":true,"sessionCapabilities":{{"list":{{}},"load":{{}}}}}}}}}}'
      ;;
    *'"method":"session/list"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"sessions":[{{"sessionId":"agy-s1","cwd":"{cwd}","title":"Agy Thread","updatedAt":"2026-12-01T15:00:00Z"}}]}}}}'
      ;;
    *'"method":"session/load"'*)
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"agy-s1","update":{{"sessionUpdate":"user_message_chunk","content":{{"type":"text","text":"Inspect main.rs"}}}}}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"agy-s1","update":{{"sessionUpdate":"agent_message_chunk","messageId":"step-14","content":{{"type":"text","text":"Checked it."}}}}}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"agy-s1","update":{{"sessionUpdate":"cursor_update","cursorId":"cur-9","capabilities":{{"fork":{{}}}}}}}}}}'
      printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"models":{{"currentModelId":"gemini-3-pro"}}}}}}'
      ;;
  esac
done
"#,
        cwd = root.display()
    );
    fs::write(&script, body).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let reg = sage_binding_acp::AntigravityBindingRegistration::admitted_for_test(
        Path::new(&script),
        "1.5.19",
    );
    let binding = reg.admitted().unwrap();
    let cancel = AtomicBool::new(false);
    let listed = sage_binding_acp::import_runner::scan_antigravity_sessions(
        &binding,
        std::slice::from_ref(&root),
        &cancel,
    )
    .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].external_session_id, "agy-s1");
    let loaded =
        sage_binding_acp::import_runner::load_antigravity_sessions(&binding, &listed, &cancel)
            .unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].model_id.as_deref(), Some("gemini-3-pro"));
    assert_eq!(loaded[0].turns.len(), 1);
    assert_eq!(
        loaded[0].turns[0].native_turn_id.as_deref(),
        Some("cursor:cur-9")
    );
    assert_eq!(loaded[0].turns[0].items.len(), 2);
}

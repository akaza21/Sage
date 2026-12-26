//! Black-box contract tests for Editor Source Control, multi-root workspace,
//! save-conflict / in-flight dirty safety, and Right Pane artifact filtering.
//!
//! Contracts locked in:
//! 1. `git_scoped_file_diff` strictly isolates staged index hunks vs unstaged worktree hunks.
//! 2. Multi-root `git_commit` targeting root #2 commits only root #2 while leaving root #1 untouched,
//!    and multi-root `.gitignore`-aware search spans all roots while excluding ignored files.
//! 3. `resolve_post_save_dirty` keeps `dirty = true` when edits occur while an async save is in flight,
//!    and `rebase_and_save_editor_document` resolves a save conflict by overwriting disk cleanly.
//! 4. `collect_chat_artifact_summaries` does not turn plain or heading-only assistant prose into
//!    synthetic `"Doc"` artifacts while still collecting explicit plans and Mermaid diagrams (S-67).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sage_acp_protocol::contract::{
    BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageItemId,
    SageProjectId, SageTurnId,
};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
use sage_acp_store::{
    ItemContent, ItemOrigin, ItemProjection, PlanEntry, PlanEntryState, TextRole, TurnProjection,
};
use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest};
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_gpui::agent::artifact_surface::merge_chat_artifacts;
use sage_gpui::editor::resolve_post_save_dirty;
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::state::LoadedChat;
use sage_ui_model::ChatViewModelCache;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-scm-contract-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_git_repo(tag: &str, seed_file: &str, seed_content: &str) -> PathBuf {
    let repo = temp_dir(tag);
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(&repo, &["config", "user.name", "Sage Contract Test"]);
    git(&repo, &["config", "user.email", "contracts@sage.local"]);
    fs::write(repo.join(seed_file), seed_content).expect("write seed");
    git(&repo, &["add", seed_file]);
    git(&repo, &["commit", "-m", "initial commit"]);
    repo
}

fn diff_lines_joined(diff: &sage_domain::editor::FileDiff) -> String {
    diff.hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .map(|l| format!("{}:{}", l.kind, l.text))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn scoped_file_diff_isolates_staged_and_unstaged_hunks() {
    let profile = temp_dir("scoped-profile");
    let repo = init_git_repo("scoped-repo", "notes.txt", "line1\nline2\nline3\n");

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("active project");
    let root_id = project.roots[0].id.clone();
    let res = ResourceRef {
        root_id,
        relative_path: "notes.txt".into(),
    };

    // Stage a change on line1, then make a separate unstaged change on line3.
    fs::write(repo.join("notes.txt"), "STAGED_LINE1\nline2\nline3\n").unwrap();
    runtime.git_stage(&project.id, &res).expect("stage file");
    fs::write(
        repo.join("notes.txt"),
        "STAGED_LINE1\nline2\nUNSTAGED_LINE3\n",
    )
    .unwrap();

    let staged = runtime
        .git_scoped_file_diff(&project.id, &res, Some(GitDiffScope::Staged))
        .expect("staged diff");
    let unstaged = runtime
        .git_scoped_file_diff(&project.id, &res, Some(GitDiffScope::Unstaged))
        .expect("unstaged diff");

    let staged_text = diff_lines_joined(&staged);
    let unstaged_text = diff_lines_joined(&unstaged);

    assert!(
        staged_text.contains("added:STAGED_LINE1"),
        "staged diff missing staged hunk: {staged_text}"
    );
    assert!(
        !staged_text.contains("UNSTAGED_LINE3"),
        "staged diff leaked unstaged hunk: {staged_text}"
    );
    assert!(
        unstaged_text.contains("added:UNSTAGED_LINE3"),
        "unstaged diff missing unstaged hunk: {unstaged_text}"
    );
    assert!(
        !unstaged_text.contains("added:STAGED_LINE1"),
        "unstaged diff leaked staged addition: {unstaged_text}"
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn multi_root_commit_targets_root_two_and_search_respects_gitignore() {
    let profile = temp_dir("multi-profile");
    let repo1 = init_git_repo("multi-r1", "alpha.txt", "alpha_seed\n");
    let repo2 = init_git_repo("multi-r2", "beta.txt", "beta_seed\n");

    fs::write(repo2.join(".gitignore"), "ignored_dir/\n").unwrap();
    fs::create_dir_all(repo2.join("ignored_dir")).unwrap();
    fs::write(repo2.join("ignored_dir/secret.txt"), "NEEDLE_TOKEN\n").unwrap();
    fs::write(repo2.join("visible.txt"), "NEEDLE_TOKEN\n").unwrap();
    git(&repo2, &["add", ".gitignore", "visible.txt"]);
    git(&repo2, &["commit", "-m", "add gitignore and visible"]);

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo1).expect("create project");
    let project = snap.project.expect("active project");
    let updated = runtime
        .add_project_root(&project.id, &repo2)
        .expect("add second root");
    assert_eq!(updated.roots.len(), 2);
    let root1_id = updated.roots[0].id.clone();
    let root2_id = updated.roots[1].id.clone();

    // Stage changes in BOTH roots, then commit ONLY root #2.
    fs::write(repo1.join("alpha.txt"), "alpha_dirty_root1\n").unwrap();
    fs::write(repo2.join("beta.txt"), "beta_committed_root2\n").unwrap();
    runtime
        .git_stage(
            &project.id,
            &ResourceRef {
                root_id: root1_id.clone(),
                relative_path: "alpha.txt".into(),
            },
        )
        .expect("stage root1");
    runtime
        .git_stage(
            &project.id,
            &ResourceRef {
                root_id: root2_id.clone(),
                relative_path: "beta.txt".into(),
            },
        )
        .expect("stage root2");

    runtime
        .git_commit(&project.id, &root2_id, "commit root 2 only")
        .expect("commit root 2");

    let snapshot = runtime
        .tokio_handle()
        .block_on(
            runtime
                .engine()
                .repo_state()
                .refresh_and_wait(&project.id, sage_repo_state::RefreshReason::UserRefresh),
        )
        .expect("git status");
    let status = &snapshot.status;
    let st1 = status
        .roots
        .iter()
        .find(|r| r.root_id == root1_id)
        .expect("root1 status");
    let st2 = status
        .roots
        .iter()
        .find(|r| r.root_id == root2_id)
        .expect("root2 status");

    assert!(
        st2.changes.is_empty(),
        "root2 should be clean after commit, got: {:?}",
        st2.changes
    );
    assert!(
        git(&repo2, &["log", "-1", "--pretty=%s"]).contains("commit root 2 only"),
        "root2 HEAD should contain root 2 commit"
    );
    assert!(
        !st1.changes.is_empty(),
        "root1 staged change must remain untouched"
    );
    assert!(
        !git(&repo1, &["log", "-1", "--pretty=%s"]).contains("commit root 2 only"),
        "root1 HEAD must not receive root 2 commit"
    );

    // Multi-root search must find `visible.txt` in root #2 and skip `.gitignore`d `secret.txt`.
    let options = sage_workspace::search::WorkspaceSearchOptions {
        case_sensitive: true,
        whole_word: true,
        ..Default::default()
    };
    let (hits, _) = runtime
        .search_workspace(&project.id, "NEEDLE_TOKEN", &options, &Default::default())
        .expect("multi-root search");
    assert!(
        hits.iter()
            .any(|h| h.resource.root_id == root2_id && h.resource.relative_path == "visible.txt"),
        "expected match in root2 visible.txt, got: {hits:?}"
    );
    assert!(
        !hits
            .iter()
            .any(|h| h.resource.relative_path.contains("ignored_dir")),
        "gitignored file leaked into search hits: {hits:?}"
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo1);
    let _ = fs::remove_dir_all(repo2);
}

#[test]
fn in_flight_edit_preserves_dirty_and_conflict_overwrite_rebases_disk() {
    // 1. Pure dirty-flag contract across async save completion.
    assert!(
        !resolve_post_save_dirty("hello", "hello", 7, 7),
        "clean when no edits occurred during save"
    );
    assert!(
        resolve_post_save_dirty("hello", "hello world", 7, 8),
        "must stay dirty when user edited during in-flight async save"
    );

    // 2. Real save conflict followed by explicit Keep mine / Overwrite via rebase_and_save.
    let profile = temp_dir("conflict-profile");
    let repo = temp_dir("conflict-repo");
    fs::write(repo.join("app.rs"), "fn v() -> u32 { 1 }\n").unwrap();

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("active project");
    let res = ResourceRef {
        root_id: project.roots[0].id.clone(),
        relative_path: "app.rs".into(),
    };

    let opened = runtime
        .open_editor_document(&project.id, &res)
        .expect("open document");
    fs::write(repo.join("app.rs"), "fn v() -> u32 { 2 /* disk */ }\n").unwrap();

    let conflict = runtime
        .save_editor_document(
            &project.id,
            BufferSnapshotRequest {
                resource: res.clone(),
                base: opened.base,
                line_ending: opened.line_ending.clone(),
                encoding: opened.encoding,
                content: "fn v() -> u32 { 3 /* mine */ }\n".into(),
                revision: opened.buffer.revision + 1,
            },
        )
        .expect("save detects conflict");
    assert_eq!(conflict.outcome, "conflict");
    assert!(
        fs::read_to_string(repo.join("app.rs"))
            .unwrap()
            .contains("/* disk */")
    );

    let overwritten = runtime
        .rebase_and_save_editor_document(
            &project.id,
            BufferRebaseRequest {
                resource: res.clone(),
                expected_disk: conflict.document.disk,
                line_ending: opened.line_ending,
                encoding: opened.encoding,
                content: "fn v() -> u32 { 3 /* mine */ }\n".into(),
                revision: conflict.document.buffer.revision + 1,
            },
        )
        .expect("rebase and overwrite");
    assert_eq!(overwritten.outcome, "saved");
    assert_eq!(
        fs::read_to_string(repo.join("app.rs")).unwrap(),
        "fn v() -> u32 { 3 /* mine */ }\n"
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn collect_artifacts_ignores_plain_long_prose_but_keeps_real_artifacts() {
    let profile = temp_dir("art-profile");
    let repo = temp_dir("art-repo");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("active project");
    let chat_id = runtime.create_chat(&project.id).expect("create chat");
    let mut page = runtime
        .load_chat_page(&project.id, &chat_id)
        .expect("load empty page");

    let pid: SageProjectId = page.project_id.clone();
    let cid: SageChatId = page.chat_id.clone();
    let sid = SageAgentSessionId::parse(Uuid::new_v4().to_string()).unwrap();
    let tid = SageTurnId::parse(Uuid::new_v4().to_string()).unwrap();
    let make_item = |ordinal: u64, content: ItemContent| ItemProjection {
        id: SageItemId::parse(Uuid::new_v4().to_string()).unwrap(),
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: sid.clone(),
        turn_id: tid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(1),
        tool_state: None,
        content,
    };
    let make_turn = |items: Vec<ItemProjection>| TurnProjection {
        conversation_target: true,
        attached_context: Vec::new(),
        session_action: None,
        command: None,
        id: tid.clone(),
        session_id: sid.clone(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        state: TurnState::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1,
        updated_at: 1,
        terminal_at: Some(1),
        usage: None,
        terminal_reason: None,
        items: BoundedVec::new("items", items).unwrap(),
        activities: BoundedVec::new("activities", Vec::new()).unwrap(),
        browser_operations: BoundedVec::new("browser_operations", Vec::new()).unwrap(),
        browser_operations_collapsed: 0,
        session_activities: Vec::new(),
    };

    // Case 1: Plain 250-char assistant prose must produce ZERO artifacts.
    let plain_prose = "This is a normal conversational answer explaining how the build ran and why everything looks healthy. ".repeat(3);
    assert!(plain_prose.len() >= 200);
    page.turns = BoundedVec::new(
        "turns",
        vec![make_turn(vec![make_item(
            1,
            ItemContent::Text {
                role: TextRole::Assistant,
                text: SafeText::new("text", plain_prose).unwrap(),
                phase: None,
            },
        )])],
    )
    .unwrap();
    let mut cache_plain = ChatViewModelCache::new();
    let view_plain = cache_plain.apply_page(&page).clone();
    let loaded_plain = LoadedChat {
        page: page.clone(),
        cache: cache_plain,
        view: view_plain,
    };
    assert!(
        merge_chat_artifacts(&[], Some(&loaded_plain), &[], &[]).is_empty(),
        "plain 200+ char prose must not become a synthetic Doc artifact"
    );

    // Case 2: Mermaid diagrams ARE collected; Plan task lists live in Overview Tasks (AA6) and
    // ordinary heading prose is NOT scraped into a synthetic Doc artifact (S-67).
    let plan_entries = BoundedVec::new(
        "entries",
        vec![PlanEntry {
            label: SafeText::new("label", "Verify scoped diffs").unwrap(),
            state: PlanEntryState::Completed,
        }],
    )
    .unwrap();
    page.turns = BoundedVec::new(
        "turns",
        vec![make_turn(vec![
            make_item(
                1,
                ItemContent::Plan {
                    entries: plan_entries,
                    markdown: None,
                },
            ),
            make_item(
                2,
                ItemContent::Text {
                    role: TextRole::Assistant,
                    text: SafeText::new(
                        "text",
                        "## Architecture\n\n```mermaid\nflowchart TD\n  A --> B\n```\n",
                    )
                    .unwrap(),
                    phase: None,
                },
            ),
        ])],
    )
    .unwrap();
    let mut cache_real = ChatViewModelCache::new();
    let view_real = cache_real.apply_page(&page).clone();
    let loaded_real = LoadedChat {
        page,
        cache: cache_real,
        view: view_real,
    };
    let kinds: Vec<&'static str> = merge_chat_artifacts(&[], Some(&loaded_real), &[], &[])
        .into_iter()
        .map(|a| a.kind)
        .collect();
    assert!(
        !kinds.contains(&"Plan"),
        "AA6: Plan task lists must NOT appear in Artifacts: {kinds:?}"
    );
    assert!(
        kinds.contains(&"Diagram"),
        "missing Mermaid Diagram artifact: {kinds:?}"
    );
    assert!(
        !kinds.contains(&"Doc"),
        "ordinary heading prose must NOT be scraped into a synthetic Doc artifact: {kinds:?}"
    );

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo);
}

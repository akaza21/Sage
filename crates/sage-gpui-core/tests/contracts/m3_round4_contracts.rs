//! Lean black-box regression contracts for PR #1168 Round-4 real-app fixes.
//!
//! Contracts locked in:
//! 1. `RemoteHostSession::call` succeeds from GPUI `cx.spawn` (non-Tokio executor) without panic.
//! 2. Remote project browse, list, open, save, search, replace, diff, stage, commit, history, stashes,
//!    and worktrees run on the remote daemon.
//! 3. `apply_remote_resync_snapshot` marks `open_requests.loaded`, refreshes missing Git status,
//!    triggers daemon harness discovery, `prompt_open_project_folder` opens `RemoteFolderPicker`,
//!    and `mark_host_connecting` + `friendly_connect_error` provide immediate plain-language UX.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::editor::{BufferSnapshotRequest, TextEncoding};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::frame::{HostCapabilities, PROTOCOL_VERSION, WireFrame};
use sage_host_protocol::id::{
    HostId, HostInstanceId, RemoteArch, RemoteOsKind, RemotePath, RemoteServerKind,
};
use sage_host_protocol::route::{HostConnectionState, RouteKind, SshTarget};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, ResyncSnapshot, TerminalOpRequest, TerminalOpResponse,
};
use sage_host_runtime::{HostBackend as _, HostRunMode, LocalHostEngine};
use sage_remote_transport::TransportError;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget,
};
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions};
use uuid::Uuid;

use sage_gpui_core::runtime::{BackendRuntime, FileQuery, WorktreeUsers, friendly_connect_error};
use sage_gpui_core::state::{ActiveOverlay, WorkbenchState, prompt_open_project_folder};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-r4-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct RuntimeGuard(BackendRuntime, PathBuf);
impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        self.0.shutdown_background_workers();
        let _ = fs::remove_dir_all(&self.1);
    }
}

struct EngineGuard(Arc<LocalHostEngine>, PathBuf);
impl Drop for EngineGuard {
    fn drop(&mut self) {
        self.0.shutdown_blocking();
        let _ = fs::remove_dir_all(&self.1);
    }
}

fn sample_record(iid: HostInstanceId, name: &str) -> RemoteHostRecord {
    RemoteHostRecord {
        host_id: iid.to_string(),
        display_name: name.to_owned(),
        routes: vec![RemoteHostRoute::DirectSsh {
            target: RemoteHostSshTarget {
                user: Some("dev".into()),
                host: "ubuntu-box".into(),
                port: Some(22),
                identity_file: None,
                proxy_jump: None,
            },
        }],
        preferred_route_kind: Some("directSsh".into()),
        os_kind: Some(RemoteHostOsKind::Linux),
        arch: None,
        tailnet_name: None,
        always_on: false,
        auto_connect: false,
        idle_shutdown_policy: IdleShutdownPolicy::Exit30m,
        max_access_mode: SessionAccessMode::Auto,
        connect_timeout_secs: 15,
        last_seen_ms: None,
        cached_summary: None,
    }
}

/// Real in-memory duplex bridge to an actual `LocalHostEngine` acting as a remote daemon.
struct RealEngineConnector {
    engine: Arc<LocalHostEngine>,
    host_name: String,
    status_calls: Arc<AtomicUsize>,
}

impl TransportConnector for RealEngineConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let engine = Arc::clone(&self.engine);
        let host_name = self.host_name.clone();
        let status_calls = Arc::clone(&self.status_calls);
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (client_read, client_write) = tokio::io::split(client_io);
            let (mut srv_read, mut srv_write) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::default();
                let mut client_id = String::from("test-client");
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut srv_read, &mut asm).await {
                    match frame {
                        WireFrame::Hello { client_id: cid, .. } => {
                            client_id = cid;
                            let ack = WireFrame::HelloAck {
                                protocol_version: PROTOCOL_VERSION,
                                host_id: engine.host_instance_id(),
                                event_log_id: engine.event_log_id(),
                                host_name: host_name.clone(),
                                os: RemoteOsKind::Linux,
                                arch: RemoteArch::X86_64,
                                always_on: true,
                                daemon_owned_by_us: true,
                                host_version: env!("CARGO_PKG_VERSION").into(),
                                daemon_pid: std::process::id(),
                                remote_server_kind: RemoteServerKind::Daemon,
                                capabilities: HostCapabilities::default(),
                                resume_event_seq: engine.event_seq(),
                                replay_available: true,
                            };
                            if write_ssh_wire_frame(&mut srv_write, &ack, true)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        WireFrame::Ping { nonce } => {
                            let _ = write_ssh_wire_frame(
                                &mut srv_write,
                                &WireFrame::Pong { nonce },
                                true,
                            )
                            .await;
                        }
                        WireFrame::RpcRequest {
                            req_id, payload, ..
                        } => {
                            if matches!(
                                payload,
                                HostRequest::GitOp(
                                    sage_host_protocol::rpc::GitOpRequest::Status { .. }
                                )
                            ) {
                                status_calls.fetch_add(1, Ordering::SeqCst);
                            }
                            let res = engine.dispatch(&client_id, payload).await;
                            let reply = WireFrame::RpcResponse {
                                req_id,
                                result: res,
                                trace_spans: None,
                            };
                            if write_ssh_wire_frame(&mut srv_write, &reply, true)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            });
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(client_read)),
                writer: Box::new(LengthPrefixedWriter(client_write)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(Some("dev".into()), "ubuntu-box", Some(22), None, None)
                        .unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[gpui::test]
fn gpui_cx_spawn_session_call_does_not_panic_without_tokio_reactor(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let local_dir = temp_dir("cxspawn-local");
    let remote_dir = temp_dir("cxspawn-remote");
    let local_rt = BackendRuntime::open_in(local_dir.clone()).expect("open local");
    let _local_guard = RuntimeGuard(local_rt.clone(), local_dir);
    let remote_engine = Arc::new(
        LocalHostEngine::open_in(
            remote_dir.clone(),
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: true,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open remote daemon"),
    );
    let _remote_guard = EngineGuard(Arc::clone(&remote_engine), remote_dir);

    let iid = remote_engine.host_instance_id();
    let conn = Arc::new(RealEngineConnector {
        engine: Arc::clone(&remote_engine),
        host_name: "ubuntu-dev".into(),
        status_calls: Arc::new(AtomicUsize::new(0)),
    });
    let session = local_rt
        .tokio_handle()
        .block_on(RemoteHostSession::connect_once(
            conn,
            SessionConfig {
                client_id: "gpui-cx-spawn-test".into(),
                client_version: env!("CARGO_PKG_VERSION").into(),
                expected_host_id: Some(iid),
                auth_proof: None,
            },
        ))
        .expect("connect session");

    // Calling `session.call` directly inside GPUI `cx.spawn` (NO Tokio reactor on this thread)
    // must succeed without panicking (`RC 5062632705`).
    let outcome = Arc::new(std::sync::Mutex::new(None));
    let out_slot = Arc::clone(&outcome);
    cx.spawn({
        let session = Arc::clone(&session);
        async move |_| {
            let res = session
                .call("gpui-cx-spawn-test", HostRequest::HostStatus)
                .await;
            *out_slot.lock().unwrap() = Some(res);
        }
    })
    .detach();
    for _ in 0..50 {
        cx.run_until_parked();
        if outcome.lock().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let resp = outcome
        .lock()
        .unwrap()
        .take()
        .expect("HostStatus task must complete from cx.spawn")
        .expect("HostStatus must succeed from cx.spawn");
    assert!(matches!(resp, HostResponse::HostStatus(st) if st.host_id == iid));
    session.shutdown();
}

fn repository_and_file_actions_of_a_remote_project(
    rt: &BackendRuntime,
    pid: &str,
    hello: &ResourceRef,
    repo: &Path,
) {
    let root = &hello.root_id;
    let head = run_git(repo, &["rev-parse", "HEAD"]);
    let graph = rt.commit_graph(pid, root, None).unwrap();
    assert_eq!(graph.commits.len(), 2);
    assert!(graph.commits[0].is_head && graph.commits[0].oid == head);
    let refs = rt.graph_refs(pid, root).unwrap();
    let again = rt.commit_graph_with_refs(pid, root, &refs, 1).unwrap();
    assert_eq!(again.commits[0].oid, head);
    assert!(rt.commit_graph(pid, root, again.next).is_ok());
    assert_eq!(rt.commit_files(pid, root, &head).unwrap().0.len(), 1);
    assert_eq!(rt.file_commits(pid, hello, 10).unwrap().len(), 2);

    let read = |name: &str| fs::read_to_string(repo.join(name)).unwrap();
    let committed = read("hello.txt");
    fs::write(repo.join("hello.txt"), "put away, awayish\n").unwrap();
    let stamps = rt.repo_stamps(pid);
    rt.git_save_stash(pid, root, Some("later")).unwrap();
    let moved = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        rt.repo_stamps(pid) != stamps
    });
    assert!(moved, "the graph and the stashes follow the other host");
    assert_eq!(read("hello.txt"), committed);
    let stashes = rt.git_stashes(pid, root).unwrap().stashes;
    assert!(stashes[0].message.contains("later"));
    rt.git_restore_stash(pid, root, &stashes[0].oid, false)
        .unwrap();
    assert_eq!(read("hello.txt"), "put away, awayish\n");
    assert!(rt.git_stashes(pid, root).unwrap().stashes.is_empty());

    let folder = repo.with_file_name("beside");
    let path = folder.to_string_lossy();
    rt.git_add_worktree(pid, root, "beside", &path).unwrap();
    let listed = rt.git_worktrees(pid, root, &[]).unwrap();
    assert!(
        listed
            .iter()
            .any(|w| w.worktree.is_open_here && w.worktree.is_main)
    );
    let side = listed.iter().find(|w| !w.worktree.is_main).unwrap();
    let users = WorktreeUsers {
        projects: Vec::new(),
        open_files: Vec::new(),
        done_threads: [].into(),
    };
    assert!(side.opens.is_none());
    let host = rt.host_for_project(pid);
    let ask = |request| rt.call_host_blocking(host, request).unwrap();
    let remote_folder = RemotePath::new(path.clone()).unwrap();
    let opened = rt.create_project_on_host(host, remote_folder);
    let opened = rt.tokio_handle().block_on(opened).unwrap();
    let other = opened.project.unwrap().id;
    let listed = rt.git_worktrees(pid, root, &[]).unwrap();
    let now = listed.iter().find(|w| !w.worktree.is_main).unwrap();
    assert_eq!(now.opens.as_ref(), Some(&other));
    let shell = ask(HostRequest::TerminalOp(TerminalOpRequest::Open {
        project_id: other.clone(),
        cwd: None,
        cols: 80,
        rows: 24,
        initial_command: None,
    }));
    let HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. }) = shell else {
        panic!("no terminal: {shell:?}");
    };
    let refused = rt.git_remove_worktree(pid, root, side, &users);
    let refused = refused.unwrap_err().public_message();
    assert!(refused.contains("terminal is open"), "{refused}");
    ask(HostRequest::TerminalOp(TerminalOpRequest::Close { handle }));
    rt.git_remove_worktree(pid, root, now, &users).unwrap();
    assert!(!folder.exists());
    let is_hidden = |projects: &[sage_domain::project::ProjectListItem]| {
        let mut projects = projects.iter();
        projects.any(|project| project.id == other && project.worktree_deleted)
    };
    assert!(is_hidden(&rt.bootstrap_for_host(host).unwrap().projects));
    fs::create_dir(&folder).unwrap();
    let remote_folder = RemotePath::new(folder.to_string_lossy()).unwrap();
    let opened = rt.create_project_on_host(host, remote_folder);
    let opened = rt.tokio_handle().block_on(opened).unwrap();
    assert!(!is_hidden(&opened.projects));

    let copy = rt
        .copy_workspace_file(
            pid,
            hello,
            &ResourceRef {
                root_id: root.clone(),
                relative_path: String::new(),
            },
        )
        .unwrap();
    assert_eq!(read(&copy.relative_path), "put away, awayish\n");
    let spec = ReplaceSpec {
        query: "away".into(),
        replacement: "back".into(),
        case_sensitive: false,
        whole_word: true,
        use_regex: false,
        preserve_case: false,
    };
    let (hits, _) = rt
        .search_workspace(
            pid,
            "away",
            &WorkspaceSearchOptions {
                whole_word: true,
                ..Default::default()
            },
            &SearchControl::default(),
        )
        .unwrap();
    let hit = hits.iter().find(|hit| hit.resource == copy).unwrap();
    let shown = ShownMatches {
        resource: copy.clone(),
        replaced: [((hit.line_number, hit.column_number), true)].into(),
    };
    let files = vec![(shown, hit.fingerprint.clone())];
    let report = rt
        .replace_in_files(pid, &spec, files, &AtomicBool::new(false))
        .unwrap();
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(read(&copy.relative_path), "put back, awayish\n");
    let beside = |path| rt.git_scoped_file_diff(pid, &copy, Some(GitDiffScope::File(path)));
    let compared = beside(repo.join("hello.txt")).unwrap();
    let mut lines = compared.hunks.iter().flat_map(|hunk| &hunk.lines);
    assert!(lines.any(|line| line.text.contains("away")));
    assert!(beside(repo.with_file_name("elsewhere.txt")).is_err());
    assert!(rt.undo_replace(pid, report.replaced).is_empty());
    assert_eq!(read(&copy.relative_path), "put away, awayish\n");
    fs::remove_file(repo.join(&copy.relative_path)).unwrap();
    fs::write(repo.join("hello.txt"), committed).unwrap();
}

#[test]
fn remote_daemon_folder_browse_workspace_crud_search_diff_and_commit_contract() {
    let local_dir = temp_dir("e2e-local");
    let remote_dir = temp_dir("e2e-remote");
    let repo_parent = temp_dir("e2e-repos");
    let repo_dir = repo_parent.join("demo-repo");
    fs::create_dir_all(&repo_dir).expect("create repo dir");
    fs::write(repo_dir.join("hello.txt"), "alpha line\n").expect("write hello.txt");
    run_git(&repo_dir, &["init"]);
    run_git(&repo_dir, &["checkout", "-B", "main"]);
    run_git(&repo_dir, &["config", "user.email", "sage@example.com"]);
    run_git(&repo_dir, &["config", "user.name", "Sage Test"]);
    run_git(&repo_dir, &["config", "core.autocrlf", "false"]);
    run_git(&repo_dir, &["add", "hello.txt"]);
    run_git(&repo_dir, &["commit", "-m", "initial commit"]);

    let local_rt = BackendRuntime::open_in(local_dir.clone()).expect("open local");
    let _local_guard = RuntimeGuard(local_rt.clone(), local_dir);
    let remote_engine = Arc::new(
        LocalHostEngine::open_in(
            remote_dir.clone(),
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: true,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open remote daemon"),
    );
    let _remote_guard = EngineGuard(Arc::clone(&remote_engine), remote_dir);

    let iid = remote_engine.host_instance_id();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Ubuntu Box");
    local_rt.upsert_remote_host(rec.clone()).expect("upsert");
    let status_calls = Arc::new(AtomicUsize::new(0));
    let conn = Arc::new(RealEngineConnector {
        engine: Arc::clone(&remote_engine),
        host_name: "ubuntu-box".into(),
        status_calls: Arc::clone(&status_calls),
    });
    local_rt
        .tokio_handle()
        .block_on(local_rt.connect_test_remote_session(rec, conn))
        .expect("connect");

    // 1. Remote directory browsing (`RC 5062632714`, `5063053330`).
    let parent_rp = RemotePath::new(repo_parent.to_string_lossy().into_owned()).unwrap();
    let (cur, _parent, dirs) = local_rt
        .tokio_handle()
        .block_on(local_rt.list_remote_dirs_on_host(remote, Some(parent_rp)))
        .expect("list_remote_dirs_on_host");
    assert!(!cur.as_str().is_empty());
    assert!(
        !cur.as_str().starts_with(r"\\?\"),
        "remote dir path must not expose Windows verbatim prefix: {}",
        cur.as_str()
    );
    assert!(
        dirs.iter().any(|d| d.name == "demo-repo"),
        "expected demo-repo in {dirs:?}"
    );

    // 2. Create remote project -> host_for_project resolves to Remote(iid).
    let repo_rp = RemotePath::new(repo_dir.to_string_lossy().into_owned()).unwrap();
    let boot = local_rt
        .create_project_for_host(remote, repo_rp)
        .expect("create remote project");
    let project = boot.project.expect("active project");
    let pid = project.id.clone();
    let root_id = project.roots[0].id.clone();
    assert_eq!(local_rt.host_for_project(&pid), remote);

    // 3. List remote directory (`RC 5062632717`).
    let listing = local_rt
        .list_directory(&pid, &root_id, "")
        .expect("remote list_directory");
    assert!(listing.entries.iter().any(|e| e.name == "hello.txt"));

    // 4. Open & save remote editor document.
    let res = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "hello.txt".into(),
    };
    let doc = local_rt
        .open_editor_document(&pid, &res)
        .expect("remote open_editor_document");
    assert_eq!(doc.buffer.content, "alpha line\n");
    let saved = local_rt
        .save_editor_document(
            &pid,
            BufferSnapshotRequest {
                resource: res.clone(),
                base: doc.base,
                line_ending: doc.line_ending,
                encoding: TextEncoding::default(),
                content: "alpha line\nbeta needle\n".into(),
                revision: 1,
            },
        )
        .expect("remote save_editor_document");
    assert_eq!(saved.outcome, "saved");
    assert_eq!(
        fs::read_to_string(repo_dir.join("hello.txt")).unwrap(),
        "alpha line\nbeta needle\n"
    );

    // 5. Search remote workspace.
    let (hits, _trunc) = local_rt
        .search_workspace(
            &pid,
            "beta needle",
            &WorkspaceSearchOptions::default(),
            &SearchControl::default(),
        )
        .expect("remote search_workspace");
    assert!(
        hits.iter()
            .any(|h| h.resource.relative_path == "hello.txt" && h.preview.contains("beta needle")),
        "expected remote search hit, got {hits:?}"
    );

    // 6. Remote Git status, diff, stage, and commit.
    let status = local_rt
        .tokio_handle()
        .block_on(local_rt.fetch_remote_repo_status(remote, &pid, true))
        .expect("remote git status");
    assert!(status.roots.iter().any(|r| r.state == "repository"));

    let diff = local_rt
        .git_file_diff(&pid, &res)
        .expect("remote git_file_diff");
    assert!(
        diff.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.text.contains("beta needle")),
        "expected diff to include beta needle"
    );
    local_rt.git_stage(&pid, &res).expect("remote git_stage");
    local_rt
        .git_commit(&pid, &root_id, "remote commit test")
        .expect("remote git_commit");
    assert_eq!(
        run_git(&repo_dir, &["log", "-1", "--pretty=%s"]),
        "remote commit test"
    );

    repository_and_file_actions_of_a_remote_project(&local_rt, &pid, &res, &repo_dir);

    // 8. Daemon harness discovery runs automatically on startup (no harness stuck in "detecting").
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if !remote_engine
            .harness_definitions()
            .iter()
            .any(|h| h.install_state == "detecting")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !remote_engine
            .harness_definitions()
            .iter()
            .any(|h| h.install_state == "detecting"),
        "daemon must finish startup harness discovery"
    );

    // 9. Round-5 contracts: UTF-8/indent/long-line/regex search `preview_match` (`5063053297`),
    //    multi-pattern include globs (`5063053320`), remote `find_files` (`5063053322`),
    //    `keep_unsaved_text` (`5063053303`), `DiscardShown` stale-diff refusal (`5063053307`),
    //    amend without new message (`5063053317`), non-origin push + create_branch `from` (`5063053308`),
    //    `git_change_all` with conflict (`5063053314`), and bounded `RepoStateChanged` -> `Status` (`5063053301`).
    let first_oid = run_git(&repo_dir, &["rev-parse", "HEAD~1"]);
    let head_oid = run_git(&repo_dir, &["rev-parse", "HEAD"]);
    let long_prefix = "x".repeat(220);
    fs::write(
        repo_dir.join("utf8.rs"),
        format!("日本語 needle\n    indented needle here\n{long_prefix} needle tail\n"),
    )
    .unwrap();
    let (hits, _) = local_rt
        .search_workspace(
            &pid,
            "nee[a-z]+e",
            &WorkspaceSearchOptions {
                use_regex: true,
                include_patterns: vec!["*.rs".into(), "*.txt".into()],
                ..Default::default()
            },
            &SearchControl::default(),
        )
        .expect("remote regex + multi-glob search");
    assert!(
        hits.iter().any(|h| h.resource.relative_path == "utf8.rs")
            && hits.iter().any(|h| h.resource.relative_path == "hello.txt"),
        "expected hits across both *.rs and *.txt, got {hits:?}"
    );
    for hit in &hits {
        assert!(
            hit.preview.is_char_boundary(hit.preview_match.start)
                && hit.preview.is_char_boundary(hit.preview_match.end),
            "invalid char boundary in {:?}",
            hit
        );
        assert_eq!(
            &hit.preview[hit.preview_match.clone()],
            "needle",
            "wrong preview_match slice in {:?}",
            hit
        );
    }

    let found = local_rt
        .find_files(
            &pid,
            &FileQuery {
                text: "hltx".into(),
                limit: 10,
                ..Default::default()
            },
        )
        .expect("remote find_files");
    match found {
        sage_workspace::path_index::query::Outcome::Ready { results, .. } => {
            assert!(
                results.iter().any(|r| r.relative_path == "hello.txt"),
                "expected fuzzy subsequence match for hello.txt, got {results:?}"
            );
        }
        sage_workspace::path_index::query::Outcome::Superseded => {
            panic!("expected Ready outcome from remote find_files, got Superseded")
        }
    }

    let latest = AtomicU64::new(1);
    let typed = BufferSnapshotRequest {
        resource: res.clone(),
        base: local_rt
            .editor_file_on_disk(&pid, &res)
            .expect("remote editor_file_on_disk"),
        line_ending: "lf".into(),
        encoding: TextEncoding::default(),
        content: "draft".into(),
        revision: 1,
    };
    let shown = || local_rt.open_editor_document(&pid, &res).unwrap();
    local_rt.keep_unsaved_text(&pid, typed, &latest).unwrap();
    assert_eq!(shown().buffer.content, "draft", "typed text is kept there");
    latest.store(2, Ordering::Release);
    local_rt
        .forget_unsaved_text(&pid, &res, 2, &latest)
        .unwrap();
    assert_ne!(shown().buffer.content, "draft");

    // DiscardShown refuses when file changed after diff was shown.
    fs::write(
        repo_dir.join("hello.txt"),
        "alpha line\nbeta needle\nshown change\n",
    )
    .unwrap();
    let shown_diff = local_rt.git_file_diff(&pid, &res).expect("shown diff");
    fs::write(
        repo_dir.join("hello.txt"),
        "alpha line\nbeta needle\nshown change\nunseen agent edit\n",
    )
    .unwrap();
    let discard_err = local_rt
        .git_discard_shown_file(&pid, &shown_diff, None)
        .unwrap_err()
        .to_string();
    assert!(
        discard_err.contains("changed since its changes were shown"),
        "expected stale diff refusal, got: {discard_err}"
    );
    assert!(
        fs::read_to_string(repo_dir.join("hello.txt"))
            .unwrap()
            .contains("unseen agent edit"),
        "unseen edit must survive refused DiscardShown"
    );

    // Amend without new message preserves commit subject.
    local_rt.git_stage(&pid, &res).expect("stage for amend");
    local_rt
        .git_amend(&pid, &root_id, &head_oid, None)
        .expect("remote git_amend with None message");
    assert_eq!(
        run_git(&repo_dir, &["log", "-1", "--pretty=%s"]),
        "remote commit test"
    );

    // Push to non-origin remote `fork` leaves `origin` untouched; create_branch respects `from`.
    let origin_bare = repo_parent.join("origin.git");
    let fork_bare = repo_parent.join("fork.git");
    fs::create_dir_all(&origin_bare).unwrap();
    fs::create_dir_all(&fork_bare).unwrap();
    run_git(&origin_bare, &["init", "--bare"]);
    run_git(&fork_bare, &["init", "--bare"]);
    run_git(
        &repo_dir,
        &["remote", "add", "origin", &origin_bare.to_string_lossy()],
    );
    run_git(
        &repo_dir,
        &["remote", "add", "fork", &fork_bare.to_string_lossy()],
    );
    local_rt
        .git_push_remote(&pid, &root_id, "fork")
        .expect("remote push to fork");
    assert!(
        !run_git(&fork_bare, &["for-each-ref"]).is_empty(),
        "fork remote must receive pushed branch"
    );
    assert!(
        run_git(&origin_bare, &["for-each-ref"]).is_empty(),
        "origin remote must remain untouched when pushing to fork"
    );
    run_git(&repo_dir, &["branch", "base-branch", &first_oid]);
    local_rt
        .git_create_branch(&pid, &root_id, "from-first", Some("base-branch"))
        .expect("remote create_branch with from");
    assert_eq!(run_git(&repo_dir, &["rev-parse", "HEAD"]), first_oid);
    local_rt
        .git_checkout_branch(&pid, &root_id, "main")
        .expect("checkout main");

    // Stage all stages clean untracked file while leaving a conflicted file alone (`5063053314`).
    run_git(&repo_dir, &["checkout", "-b", "clash", &first_oid]);
    fs::write(repo_dir.join("hello.txt"), "side branch content\n").unwrap();
    run_git(&repo_dir, &["add", "hello.txt"]);
    run_git(&repo_dir, &["commit", "-m", "clash"]);
    run_git(&repo_dir, &["checkout", "main"]);
    let merge = Command::new("git")
        .args(["merge", "clash"])
        .current_dir(&repo_dir)
        .output()
        .expect("git merge conflict");
    assert!(!merge.status.success(), "expected merge conflict");
    fs::write(repo_dir.join("new_ok.txt"), "stage me\n").unwrap();
    let left_out = local_rt
        .git_change_all(&pid, &root_id, GitFileMutationAction::Stage)
        .expect("remote git_change_all stage with conflict");
    assert_eq!(left_out, 0, "no symlinked files should be left out");
    let porcelain = run_git(&repo_dir, &["status", "--porcelain"]);
    assert!(
        porcelain.contains("A  new_ok.txt") && porcelain.contains("UU hello.txt"),
        "expected new_ok.txt staged and hello.txt still conflicted, got:\n{porcelain}"
    );
    run_git(&repo_dir, &["merge", "--abort"]);

    // Status loop check (`5063053301`, `5064115382`): wait until no RepoStateChanged arrives for
    // a 400ms quiet window (capped at 5s) so watcher events from `merge --abort` settle before
    // counting, then verify answering RepoStateChanged with cached Status (`refresh=false`) stays <= 3.
    let mut ev_rx = remote_engine.subscribe();
    local_rt.tokio_handle().block_on(async {
        let cap = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = cap.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let quiet = remaining.min(Duration::from_millis(400));
            match tokio::time::timeout(quiet, ev_rx.recv()).await {
                Ok(Ok(seq))
                    if matches!(
                        seq.event,
                        HostEvent::RepoStateChanged {
                            project_id: Some(ref p)
                        } if p == &pid
                    ) => {}
                Ok(Ok(_)) => {}
                Err(_) | Ok(Err(_)) => break,
            }
        }
    });
    while ev_rx.try_recv().is_ok() {}
    status_calls.store(0, Ordering::SeqCst);
    local_rt.tokio_handle().block_on(async {
        let _ = local_rt.fetch_remote_repo_status(remote, &pid, true).await;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(350);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, ev_rx.recv()).await {
                Ok(Ok(seq))
                    if matches!(
                        seq.event,
                        HostEvent::RepoStateChanged {
                            project_id: Some(ref p)
                        } if p == &pid
                    ) =>
                {
                    let _ = local_rt.fetch_remote_repo_status(remote, &pid, false).await;
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
    });
    let calls_seen = status_calls.load(Ordering::SeqCst);
    assert!(
        calls_seen <= 3,
        "cached Status on RepoStateChanged must not loop; saw {calls_seen} Status RPCs in 350ms"
    );

    // Remote cancel_clone_on_host RPC reaches daemon cleanly (`5063053327`).
    local_rt
        .tokio_handle()
        .block_on(local_rt.cancel_clone_on_host(remote, "nonexistent-clone".into()))
        .expect("cancel_clone_on_host");

    // Round-6 contract (`5063327202`): opening a second remote folder B watches B and shows
    // external Git edits on focus without manual refresh, while remaining idle afterward.
    let repo_b = repo_parent.join("second-repo");
    fs::create_dir_all(&repo_b).expect("create repo_b");
    fs::write(repo_b.join("init.txt"), "one\n").expect("write init.txt");
    run_git(&repo_b, &["init"]);
    run_git(&repo_b, &["checkout", "-B", "main"]);
    run_git(&repo_b, &["config", "user.email", "sage@example.com"]);
    run_git(&repo_b, &["config", "user.name", "Sage Test"]);
    run_git(&repo_b, &["config", "core.autocrlf", "false"]);
    run_git(&repo_b, &["add", "init.txt"]);
    run_git(&repo_b, &["commit", "-m", "init b"]);
    let repo_b_rp = RemotePath::new(repo_b.to_string_lossy().into_owned()).unwrap();
    let boot_b = local_rt
        .create_project_for_host(remote, repo_b_rp)
        .expect("create second remote project");
    let pid_b = boot_b.project.expect("second project").id;
    let mut ev_rx_b = remote_engine.subscribe();
    local_rt.watch_repo_project(remote, true, Some(&pid_b));
    let _ = local_rt
        .tokio_handle()
        .block_on(local_rt.fetch_remote_repo_status(remote, &pid_b, false))
        .expect("initial status B");
    // Write a new file outside Sage, then focus window (no manual refresh).
    fs::write(repo_b.join("outside.txt"), "external change\n").expect("write outside.txt");
    local_rt.set_repo_window_focused(remote, true, Some(&pid_b));
    let mut saw_outside = false;
    local_rt.tokio_handle().block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, ev_rx_b.recv()).await {
                Ok(Ok(seq))
                    if matches!(
                        seq.event,
                        HostEvent::RepoStateChanged {
                            project_id: Some(ref p)
                        } if p == &pid_b
                    ) =>
                {
                    if let Ok(st) = local_rt
                        .fetch_remote_repo_status(remote, &pid_b, false)
                        .await
                        && st.roots.iter().any(|r| {
                            r.changes
                                .iter()
                                .any(|c| c.resource.relative_path == "outside.txt")
                        })
                    {
                        saw_outside = true;
                        break;
                    }
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
    });
    assert!(
        saw_outside,
        "external file edit in second remote repo B must appear without manual refresh"
    );
    // Confirm idle repo B does not keep polling Status.
    status_calls.store(0, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(350));
    assert_eq!(
        status_calls.load(Ordering::SeqCst),
        0,
        "idle second remote project must send zero Status RPCs"
    );

    // Round-7 contract (`5063530673`): while B is open, create a new file in A outside Sage,
    // then switch back to A -> the new file appears without a manual refresh.
    fs::write(repo_dir.join("while_away.txt"), "created while B open\n")
        .expect("write while_away.txt");
    let mut ev_rx_a = remote_engine.subscribe();
    local_rt.watch_repo_project(remote, true, Some(&pid));
    let mut saw_while_away = false;
    local_rt.tokio_handle().block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, ev_rx_a.recv()).await {
                Ok(Ok(seq))
                    if matches!(
                        seq.event,
                        HostEvent::RepoStateChanged {
                            project_id: Some(ref p)
                        } if p == &pid
                    ) =>
                {
                    if let Ok(st) = local_rt.fetch_remote_repo_status(remote, &pid, false).await
                        && st.roots.iter().any(|r| {
                            r.changes
                                .iter()
                                .any(|c| c.resource.relative_path == "while_away.txt")
                        })
                    {
                        saw_while_away = true;
                        break;
                    }
                }
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
    });
    assert!(
        saw_while_away,
        "file created in A while B was open must appear after switching back to A"
    );

    // Round-6 contract (`5063327204`): WorkspaceOp runs in spawn_blocking so a 1-worker Tokio
    // runtime can serve HostStatus concurrently with a workspace search.
    let single_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("1-worker runtime");
    let eng_c = Arc::clone(&remote_engine);
    let pid_c = pid.clone();
    single_rt.block_on(async move {
        let search = tokio::spawn({
            let eng = Arc::clone(&eng_c);
            async move {
                eng.dispatch(
                    "c1",
                    HostRequest::WorkspaceOp(sage_host_protocol::rpc::WorkspaceOpRequest::Search {
                        project_id: pid_c,
                        query: "needle".into(),
                        options: serde_json::to_value(WorkspaceSearchOptions::default()).unwrap(),
                    }),
                )
                .await
            }
        });
        let status = eng_c.dispatch("c1", HostRequest::HostStatus).await;
        assert!(matches!(status, Ok(HostResponse::HostStatus(_))));
        assert!(search.await.expect("search join").is_ok());
    });

    let _ = fs::remove_dir_all(&repo_parent);
}

#[gpui::test]
fn round4_ux_states_open_requests_loaded_remote_picker_connecting_and_local_rail_dirty(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("ux");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Offline Box");
    rt.upsert_remote_host(rec.clone()).expect("upsert");

    // 1. Connecting state + friendly error message (`RC 5062632749`).
    rt.mark_host_connecting(&rec.host_id);
    assert!(matches!(
        rt.host_connection_state(&rec.host_id),
        HostConnectionState::Connecting { .. }
    ));
    let friendly = friendly_connect_error("Offline Box", "transport error: operation timed out");
    assert!(
        friendly.contains("Could not reach Offline Box") && friendly.contains("try again"),
        "unexpected friendly error: {friendly}"
    );

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(remote, cx);
        // 2. Empty remote resync marks `open_requests.loaded = true` (`RC 5062632722`).
        s.apply_remote_resync_snapshot(
            iid,
            ResyncSnapshot {
                bootstrap: Default::default(),
                open_requests: Vec::new(),
                visible_pages: Vec::new(),
                harnesses: Vec::new(),
                repo_state: None,
                active_browser_tabs: Vec::new(),
                event_log_id: Uuid::new_v4(),
                event_seq: 1,
            },
            cx,
        );
        assert!(
            s.open_requests.is_loaded(),
            "Now must exit Checking your threads after remote resync"
        );
        // 3. Background local ProjectionChanged marks local workspace rail_dirty (`RC 5062632718`).
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: HostId::Local,
                event: HostEvent::ProjectionChanged {
                    project_id: "p1".into(),
                    chat_id: "c1".into(),
                },
            },
            cx,
        );
    });
    cx.run_until_parked();
    state.read_with(cx, |s, _| {
        assert!(
            s.hosts
                .workspaces
                .get(&HostId::Local)
                .is_some_and(|w| w.rail_dirty),
            "local workspace must remain rail_dirty after background refresh"
        );
    });

    // 4. `prompt_open_project_folder` on remote host opens `RemoteFolderPicker` (`RC 5062632714`).
    cx.update(|cx| prompt_open_project_folder(state.clone(), cx));
    state.read_with(cx, |s, _| {
        assert_eq!(s.overlay, Some(ActiveOverlay::RemoteFolderPicker));
    });
}

#[gpui::test]
fn round8_switch_during_thread_refresh_and_background_remote_turn_notification_contracts(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("r8");
    let proj_dir = temp_dir("r8-proj");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let boot = rt.create_project(&proj_dir).expect("create local project");
    let pid = boot.project.expect("local project").id;
    rt.settings()
        .set_notification_preference(sage_workbench_store::NotificationPreference::BackgroundTurns)
        .expect("enable background turn notifications");

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Remote Dev");
    rt.upsert_remote_host(rec).expect("upsert");

    let seed_chat_id = rt.create_chat(&pid).expect("create local chat");
    rt.rename_chat(&pid, &seed_chat_id, "Local Seed Thread")
        .expect("rename seed local chat");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.reload_bootstrap();
        // 1. Start a local thread-list refresh, then switch to remote IMMEDIATELY before it completes (`5064115373`).
        s.ensure_thread_list(cx);
        s.switch_host(remote, cx);
    });
    // Let the cancelled local thread-list refresh finish while on remote so `loading` would stay wedged without cancel_in_flight_load.
    cx.background_executor.advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    // Verify switching to remote stops local folder watching and remote projects never resolve local disk paths/stats.
    state.read_with(cx, |s, _| {
        assert!(
            !s.runtime.engine().repo_state().is_watching_complete(&pid),
            "switching to remote must stop local folder watching"
        );
        let remote_res = sage_domain::resource::ResourceRef {
            root_id: "root-0".into(),
            relative_path: "src/lib.rs".into(),
        };
        s.runtime.register_remote_project(iid, "rem-p1");
        assert!(s.runtime.project_root_path("rem-p1", "root-0").is_none());
        assert!(
            s.runtime
                .read_editor_disk_baseline("rem-p1", &remote_res)
                .unwrap()
                .is_none()
        );
        assert!(
            s.runtime
                .stat_editor_file_on_disk("rem-p1", &remote_res)
                .unwrap()
                .is_none()
        );
    });
    // Switch back to Local WITHOUT an extra reload_bootstrap() — ensure_thread_list must not stay stuck.
    state.update(cx, |s, cx| {
        s.switch_host(HostId::Local, cx);
    });
    cx.background_executor.advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    state.read_with(cx, |s, _| {
        assert!(
            s.thread_list()
                .rows()
                .iter()
                .any(|r| r.chat_ids.iter().any(|id| id == &seed_chat_id)),
            "switching back after mid-refresh host switch must not freeze thread list; expected {seed_chat_id}"
        );
    });

    // 2. Background remote resync bringing a newer finished_at triggers ONE notice, not two (`5064115385`).
    let make_remote_boot = |finished_at: Option<i64>| sage_domain::project::BootstrapSnapshot {
        projects: vec![sage_domain::project::ProjectListItem {
            id: "rem-p1".into(),
            name: "rem-proj".into(),
            parent_path: None,
            root_count: 1,
            last_opened_at: 2_000,
            worktree_deleted: false,
            rail_chats: vec![sage_domain::project::AgentRailChat {
                id: "rem-c1".into(),
                title: "Remote Turn".into(),
                pinned: false,
                position: 0,
                status: None,
                updated_at: Some(1_000),
                finished_at,
                last_binding_id: None,
                active_subagent_count: 0,
                parent_chat_id: None,
            }],
            rail_archived: Vec::new(),
        }],
        ..Default::default()
    };
    let make_resync = |finished_at: Option<i64>| ResyncSnapshot {
        bootstrap: make_remote_boot(finished_at),
        open_requests: Vec::new(),
        visible_pages: Vec::new(),
        harnesses: Vec::new(),
        repo_state: None,
        active_browser_tabs: Vec::new(),
        event_log_id: Uuid::new_v4(),
        event_seq: 1,
    };
    // Seed initial remote snapshot (turn not finished yet) while staying on Local.
    state.update(cx, |s, cx| {
        s.apply_remote_resync_snapshot(iid, make_resync(None), cx);
    });
    cx.run_until_parked();
    let before_toasts = state.read_with(cx, |s, _| {
        s.toasts
            .iter()
            .filter(|t| t.message.contains("Remote Turn"))
            .count()
    });
    assert_eq!(before_toasts, 0);

    // Resync with finished_at = 2_000 -> must emit 1 notice.
    state.update(cx, |s, cx| {
        s.apply_remote_resync_snapshot(iid, make_resync(Some(2_000)), cx);
    });
    cx.run_until_parked();
    let after_first = state.read_with(cx, |s, _| {
        s.toasts
            .iter()
            .filter(|t| t.message.contains("Remote Turn"))
            .count()
    });
    assert_eq!(
        after_first, 1,
        "remote resync finishing a turn while local is shown must emit exactly 1 notice"
    );

    // Repeat resync with the same finished_at = 2_000 -> must NOT emit a second notice.
    state.update(cx, |s, cx| {
        s.apply_remote_resync_snapshot(iid, make_resync(Some(2_000)), cx);
    });
    cx.run_until_parked();
    let after_repeat = state.read_with(cx, |s, _| {
        s.toasts
            .iter()
            .filter(|t| t.message.contains("Remote Turn"))
            .count()
    });
    assert_eq!(
        after_repeat, 1,
        "repeat resync must not duplicate turn notice"
    );

    let _ = fs::remove_dir_all(&proj_dir);
}

#[gpui::test]
fn round10_local_switch_or_open_racing_host_switch_and_rapid_remote_folder_opens(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let local_dir = temp_dir("r10-local");
    let local_rt = BackendRuntime::open_in(local_dir.clone()).expect("open local runtime");
    let _local_guard = RuntimeGuard(local_rt.clone(), local_dir.clone());

    let remote_dir = temp_dir("r10-remote");
    let remote_engine = Arc::new(
        LocalHostEngine::open_in(
            remote_dir.clone(),
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: true,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open remote engine"),
    );
    let _remote_guard = EngineGuard(Arc::clone(&remote_engine), remote_dir.clone());

    let local_a = local_dir.join("local-a");
    let local_b = local_dir.join("local-b");
    let local_c = local_dir.join("local-c");
    let rem_a = remote_dir.join("rem-a");
    let rem_b = remote_dir.join("rem-b");
    for d in [&local_a, &local_b, &local_c, &rem_a, &rem_b] {
        fs::create_dir_all(d).expect("mkdir");
    }

    let proj_a_id = local_rt
        .create_project(&local_a)
        .expect("create local-a")
        .project
        .unwrap()
        .id;
    let proj_b_id = local_rt
        .create_project(&local_b)
        .expect("create local-b")
        .project
        .unwrap()
        .id;
    local_rt
        .switch_project(&proj_a_id)
        .expect("start on local-a");

    let rem_proj_a = remote_engine
        .create_project(&rem_a)
        .expect("create rem-a")
        .project
        .unwrap();

    let iid = remote_engine.host_instance_id();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Remote-R10");
    local_rt
        .upsert_remote_host(rec.clone())
        .expect("save remote host");
    let conn = Arc::new(RealEngineConnector {
        engine: Arc::clone(&remote_engine),
        host_name: "Remote-R10".into(),
        status_calls: Arc::new(AtomicUsize::new(0)),
    });
    local_rt
        .tokio_handle()
        .block_on(local_rt.connect_test_remote_session(rec, conn))
        .expect("connect remote");

    let state = cx.new(|_| WorkbenchState::new(local_rt.clone()));
    let wait_until = |cx: &mut TestAppContext, cond: &dyn Fn(&WorkbenchState) -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if state.read_with(cx, |s, _| cond(s)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        cx.run_until_parked();
        state.read_with(cx, |s, _| cond(s))
    };

    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.reload_bootstrap();
        s.switch_host(remote, cx);
    });
    assert!(
        wait_until(cx, &|s| {
            s.active_project.as_ref().map(|p| p.id.as_str()) == Some(rem_proj_a.id.as_str())
        }),
        "initial remote resync must load rem-a"
    );
    // Switch back to Local so both workspaces are initialized.
    state.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
    cx.run_until_parked();
    assert_eq!(
        state.read_with(cx, |s, _| s.active_project.as_ref().map(|p| p.id.clone())),
        Some(proj_a_id.clone())
    );

    // 1. Click another local project, then switch to Remote before it finishes.
    state.update(cx, |s, cx| {
        s.open_project_folder(&proj_b_id, cx);
        s.switch_host(remote, cx);
    });
    assert!(wait_until(cx, &|s| {
        s.runtime
            .bootstrap()
            .ok()
            .and_then(|b| b.project.map(|p| p.id))
            .as_deref()
            == Some(proj_b_id.as_str())
            && s.active_project.as_ref().map(|p| p.id.as_str()) == Some(rem_proj_a.id.as_str())
    }));
    // Give the UI callback one more settle cycle after DB switch finished.
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    let (shown_host, rem_names, rem_active) = state.read_with(cx, |s, _| {
        (
            s.active_host_id(),
            s.projects
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>(),
            s.active_project.as_ref().map(|p| p.id.clone()),
        )
    });
    assert_eq!(shown_host, remote);
    assert!(
        !rem_names.iter().any(|n| n.starts_with("local-")),
        "remote host must not show local projects after racing switch: {rem_names:?}"
    );
    assert_eq!(rem_active.as_deref(), Some(rem_proj_a.id.as_str()));

    // Switching back to Local must show proj-b (matching DB).
    state.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
    cx.run_until_parked();
    assert_eq!(
        state.read_with(cx, |s, _| s.active_project.as_ref().map(|p| p.id.clone())),
        Some(proj_b_id)
    );

    // 2. Open a new local folder, then switch to Remote before it finishes.
    state.update(cx, |s, cx| {
        s.open_new_folder_async(local_c.clone(), cx);
        s.switch_host(remote, cx);
    });
    assert!(wait_until(cx, &|s| {
        s.runtime
            .bootstrap()
            .ok()
            .and_then(|b| b.project.map(|p| p.name))
            .as_deref()
            == Some("local-c")
            && s.active_project.as_ref().map(|p| p.id.as_str()) == Some(rem_proj_a.id.as_str())
    }));
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    let (rem_names_after_open, rem_active_after_open) = state.read_with(cx, |s, _| {
        (
            s.projects
                .iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>(),
            s.active_project.as_ref().map(|p| p.id.clone()),
        )
    });
    assert!(
        !rem_names_after_open.iter().any(|n| n.starts_with("local-")),
        "remote host must not show local projects after racing open_folder: {rem_names_after_open:?}"
    );
    assert_eq!(
        rem_active_after_open.as_deref(),
        Some(rem_proj_a.id.as_str())
    );

    // Switching back to Local must show local-c.
    state.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
    cx.run_until_parked();
    assert_eq!(
        state.read_with(cx, |s, _| s.active_project.as_ref().map(|p| p.name.clone())),
        Some("local-c".to_owned())
    );

    // 3. Rapidly alternate opening two remote folders six times, 30 ms apart; UI and helper must both end on rem-b.
    state.update(cx, |s, cx| s.switch_host(remote, cx));
    assert!(wait_until(cx, &|s| {
        s.active_project.as_ref().map(|p| p.id.as_str()) == Some(rem_proj_a.id.as_str())
    }));
    for step in 0..6 {
        let folder = if step % 2 == 0 {
            rem_a.clone()
        } else {
            rem_b.clone()
        };
        state.update(cx, |s, cx| s.open_new_folder_async(folder, cx));
        if step + 1 < 6 {
            std::thread::sleep(Duration::from_millis(30));
            cx.run_until_parked();
        }
    }
    assert!(
        wait_until(cx, &|s| {
            s.active_project.as_ref().map(|p| p.name.as_str()) == Some("rem-b")
        }),
        "UI must end on the last clicked remote folder (rem-b), got {:?}",
        state.read_with(cx, |s, _| s.active_project.as_ref().map(|p| p.name.clone()))
    );
    assert_eq!(
        remote_engine
            .bootstrap()
            .expect("remote bootstrap")
            .project
            .map(|p| p.name),
        Some("rem-b".to_owned()),
        "remote helper must also end on the last clicked remote folder"
    );
}

/// Real duplex bridge that can inject per-RPC delays with concurrent dispatch.
struct DelayedEngineConnector {
    engine: Arc<LocalHostEngine>,
    host_name: String,
    resync_delay_ms: Arc<AtomicU64>,
    create_delay_ms: Arc<AtomicU64>,
}

impl TransportConnector for DelayedEngineConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let engine = Arc::clone(&self.engine);
        let host_name = self.host_name.clone();
        let resync_delay_ms = Arc::clone(&self.resync_delay_ms);
        let create_delay_ms = Arc::clone(&self.create_delay_ms);
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (client_read, client_write) = tokio::io::split(client_io);
            let (mut srv_read, srv_write) = tokio::io::split(server_io);
            let srv_write = Arc::new(tokio::sync::Mutex::new(srv_write));
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::default();
                let mut client_id = String::from("test-client");
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut srv_read, &mut asm).await {
                    match frame {
                        WireFrame::Hello { client_id: cid, .. } => {
                            client_id = cid;
                            let ack = WireFrame::HelloAck {
                                protocol_version: PROTOCOL_VERSION,
                                host_id: engine.host_instance_id(),
                                event_log_id: engine.event_log_id(),
                                host_name: host_name.clone(),
                                os: RemoteOsKind::Linux,
                                arch: RemoteArch::X86_64,
                                always_on: true,
                                daemon_owned_by_us: true,
                                host_version: env!("CARGO_PKG_VERSION").into(),
                                daemon_pid: std::process::id(),
                                remote_server_kind: RemoteServerKind::Daemon,
                                capabilities: HostCapabilities::default(),
                                resume_event_seq: engine.event_seq(),
                                replay_available: true,
                            };
                            let mut w = srv_write.lock().await;
                            if write_ssh_wire_frame(&mut *w, &ack, true).await.is_err() {
                                break;
                            }
                        }
                        WireFrame::Ping { nonce } => {
                            let mut w = srv_write.lock().await;
                            let _ = write_ssh_wire_frame(&mut *w, &WireFrame::Pong { nonce }, true)
                                .await;
                        }
                        WireFrame::RpcRequest {
                            req_id, payload, ..
                        } => {
                            let delay = match &payload {
                                HostRequest::ResyncSnapshot { .. } => {
                                    resync_delay_ms.load(Ordering::SeqCst)
                                }
                                HostRequest::CreateProject { .. } => {
                                    create_delay_ms.load(Ordering::SeqCst)
                                }
                                _ => 0,
                            };
                            let eng = Arc::clone(&engine);
                            let cid = client_id.clone();
                            let w = Arc::clone(&srv_write);
                            tokio::spawn(async move {
                                if delay > 0 {
                                    tokio::time::sleep(Duration::from_millis(delay)).await;
                                }
                                let result = eng.dispatch(&cid, payload).await;
                                let mut w = w.lock().await;
                                let _ = write_ssh_wire_frame(
                                    &mut *w,
                                    &WireFrame::RpcResponse {
                                        req_id,
                                        result,
                                        trace_spans: None,
                                    },
                                    true,
                                )
                                .await;
                            });
                        }
                        _ => {}
                    }
                }
            });
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(client_read)),
                writer: Box::new(LengthPrefixedWriter(client_write)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(Some("dev".into()), "ubuntu-box", Some(22), None, None)
                        .unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[gpui::test]
fn round11_delayed_resync_open_folder_and_host_switch_contracts(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let local_dir = temp_dir("r11-local");
    let local_rt = BackendRuntime::open_in(local_dir.clone()).expect("open local runtime");
    let _local_guard = RuntimeGuard(local_rt.clone(), local_dir);

    let make_remote = |tag: &str| {
        let dir = temp_dir(tag);
        let engine = Arc::new(
            LocalHostEngine::open_in(
                dir.clone(),
                HostRunMode::Daemon {
                    idle_exit_secs: 0,
                    started_by_us: true,
                    server_kind: RemoteServerKind::Daemon,
                },
            )
            .expect("open remote engine"),
        );
        let iid = engine.host_instance_id();
        let rec = sample_record(iid, tag);
        local_rt
            .upsert_remote_host(rec.clone())
            .expect("upsert remote host");
        let resync_delay = Arc::new(AtomicU64::new(0));
        let create_delay = Arc::new(AtomicU64::new(0));
        let conn = Arc::new(DelayedEngineConnector {
            engine: Arc::clone(&engine),
            host_name: tag.into(),
            resync_delay_ms: Arc::clone(&resync_delay),
            create_delay_ms: Arc::clone(&create_delay),
        });
        local_rt
            .tokio_handle()
            .block_on(local_rt.connect_test_remote_session(rec, conn))
            .expect("connect remote");
        (
            EngineGuard(Arc::clone(&engine), dir.clone()),
            dir,
            engine,
            HostId::Remote(iid),
            resync_delay,
            create_delay,
        )
    };

    let (_g1, dir1, eng1, rem1, resync_delay1, create_delay1) = make_remote("r11-rem1");
    let (_g2, dir2, eng2, rem2, resync_delay2, _create_delay2) = make_remote("r11-rem2");
    let rem1_a = dir1.join("rem1-a");
    let rem1_b = dir1.join("rem1-b");
    let rem1_c = dir1.join("rem1-c");
    let rem2_a = dir2.join("rem2-a");
    for d in [&rem1_a, &rem1_b, &rem1_c, &rem2_a] {
        fs::create_dir_all(d).expect("mkdir");
    }
    eng1.create_project(&rem1_a).expect("seed rem1-a");
    eng2.create_project(&rem2_a).expect("seed rem2-a");

    let state = cx.new(|_| WorkbenchState::new(local_rt.clone()));
    state.update(cx, |s, _| {
        s.refresh_host_registry();
        s.reload_bootstrap();
    });
    let wait_until = |cx: &mut TestAppContext, cond: &dyn Fn(&WorkbenchState) -> bool| {
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if state.read_with(cx, |s, _| cond(s)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        cx.run_until_parked();
        state.read_with(cx, |s, _| cond(s))
    };

    // 1. Slow initial resync + valid folder open before resync answers -> folder opens AND agents load.
    resync_delay1.store(250, Ordering::SeqCst);
    state.update(cx, |s, cx| {
        s.switch_host(rem1, cx);
        s.open_new_folder_async(rem1_b.clone(), cx);
    });
    assert!(
        wait_until(cx, &|s| {
            s.active_host_id() == rem1
                && s.active_project.as_ref().map(|p| p.name.as_str()) == Some("rem1-b")
                && !s.harnesses.is_empty()
                && s.bootstrap_loaded
        }),
        "valid folder open during slow resync must show rem1-b and load remote harnesses"
    );

    // 2. Slow initial resync + failed folder open before resync answers -> error toast, still loads projects & agents.
    resync_delay2.store(250, Ordering::SeqCst);
    let missing = dir2.join("does-not-exist-r11");
    state.update(cx, |s, cx| {
        s.switch_host(rem2, cx);
        s.open_new_folder_async(missing, cx);
    });
    assert!(
        wait_until(cx, &|s| {
            s.active_host_id() == rem2
                && s.bootstrap_loaded
                && !s.projects.is_empty()
                && !s.harnesses.is_empty()
                && s.toasts
                    .iter()
                    .any(|t| t.is_error && t.message.contains("Could not open the folder"))
        }),
        "failed folder open during slow resync must still complete resync and load projects/harnesses"
    );

    // 3. Delayed remote folder open, switch to Local and back to Remote before answer -> new folder rem1-c is shown.
    resync_delay1.store(0, Ordering::SeqCst);
    state.update(cx, |s, cx| s.switch_host(rem1, cx));
    assert!(wait_until(cx, &|s| {
        s.active_host_id() == rem1
            && s.active_project.as_ref().map(|p| p.name.as_str()) == Some("rem1-b")
    }));
    create_delay1.store(250, Ordering::SeqCst);
    state.update(cx, |s, cx| {
        s.open_new_folder_async(rem1_c.clone(), cx);
        s.switch_host(HostId::Local, cx);
        s.switch_host(rem1, cx);
    });
    assert!(
        wait_until(cx, &|s| {
            s.active_host_id() == rem1
                && s.active_project.as_ref().map(|p| p.name.as_str()) == Some("rem1-c")
                && !s.harnesses.is_empty()
        }),
        "switching to Local and back while remote folder open is in flight must still show rem1-c"
    );
}

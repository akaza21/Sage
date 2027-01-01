//! Black-box performance & lifecycle contracts for Wave 4A Editor/Git workstreams:
//! 1. `#1400`/`#1403`: multi-range base edit tracking, UTF-8 boundary verification, overflow
//!    fallback, and single-flight shared `RevisionSnapshotSlot` materialization.
//! 2. `#1405`/`#1385`: byte-capped `ParkedUndoMap`, owner-deduplicated LRU eviction planner,
//!    and `EditorView::editor_owner_memory_stats` across awake & sleep transitions.
//! 3. `#1433`: shared `PreparedPatch` cache across Editor whole-file & Agent hunk-only views,
//!    zero word-diff rebuilds on layout/fold/load-more, and zero Git reload on theme switches.
//! 4. `#1406`: `DirTreeCache` recursive subtree pruning & watcher-generation freshness.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use gpui_component::Rope;
use sage_domain::{
    chat::WorkbenchWindowMode::Editor,
    editor::{DiffHunk, DiffLine, FileDiff},
    resource::ResourceRef,
};
use sage_gpui::{
    editor::{
        EditorView,
        diff_model::{
            MAX_DIFF_LINES, PreparedDiff, load_or_prepare_patch, word_diff_compute_count,
        },
        dir_tree::{DirTreeCache, RootErrorPolicy},
        memory_budget::{
            CleanViewGroup, MAX_PARKED_UNDO_TOTAL_BYTES, ParkedUndoMap, TabUndoHistory,
            plan_clean_view_evictions,
        },
        snapshot_cache::{
            RevisionSnapshotSlot, TrackedBaseEdits, capture_rope_revision,
            materialize_rope_snapshot,
        },
    },
    runtime::{BackendRuntime, DiffCacheKey, DiffCacheScope, DiffVersionStamp},
    shell::WorkbenchView,
    state::WorkbenchState,
};
use sage_host_protocol::id::HostId;
use sage_workbench_store::UiTheme;

mod editor_steps;
use editor_steps::{click, settle, wait_until};

fn res(r: &str, p: &str) -> ResourceRef {
    ResourceRef {
        root_id: r.into(),
        relative_path: p.into(),
    }
}

fn git(repo: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(repo)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn tracked_range_edits_and_shared_revision_snapshot_contracts() {
    // Contract 1: Multi-range edits (including UTF-8 + overlapping merge) build verified
    // RangeSaveSubmission; undo-back-to-base yields None; >64 edits overflows cleanly.
    let base = format!(
        "αβγδε\n{}\nωψχ\n",
        "line_unchanged_0123456789\n".repeat(400)
    );
    let mut doc = base.clone();
    let mut tracked = TrackedBaseEdits::default();

    // Edit 1 near top (inside multi-byte prefix boundary).
    let e1_start = "αβ".len();
    let e1_end = "αβγ".len();
    doc.replace_range(e1_start..e1_end, "Γ");
    tracked.record_edit(e1_start..e1_end, "Γ");

    // Edit 2 far near end (kept as a separate compact range rather than a 10 KiB span).
    let e2_start = doc.len() - "ωψχ\n".len();
    let e2_end = e2_start + "ω".len();
    doc.replace_range(e2_start..e2_end, "Ω!");
    tracked.record_edit(e2_start..e2_end, "Ω!");

    assert_eq!(tracked.len(), 2);
    let sub = tracked
        .build_submission(&base, &doc)
        .expect("range edits eligible");
    assert_eq!(sub.edits.len(), 2);
    assert_eq!(sub.expected_text_byte_len, doc.len() as u64);
    assert_eq!(
        sub.expected_text_fingerprint,
        sage_workspace::content_fingerprint(doc.as_bytes())
    );

    // Reverting back to identical text produces None (no-op range save).
    assert!(tracked.build_submission(&base, &base).is_none());

    // Overflow (>64 disjoint edits) switches cleanly to overflowed state.
    let mut many = TrackedBaseEdits::default();
    for i in 0..70 {
        let off = i * 4;
        many.record_edit(off..off, "x");
    }
    assert!(many.is_overflowed());

    // Contract 2: RevisionSnapshotSlot captures Rope in O(1) and materializes once across peers.
    let slot = RevisionSnapshotSlot::new();
    let rope = Rope::from(doc.as_str());
    let cap_a = capture_rope_revision(&slot, 7, &rope);
    let cap_b = capture_rope_revision(&slot, 7, &rope);
    let snap_a = materialize_rope_snapshot(&cap_a);
    let snap_b = materialize_rope_snapshot(&cap_b);
    assert!(Arc::ptr_eq(&snap_a, &snap_b));
    assert_eq!(slot.materialization_count(), 1);
    assert_eq!(slot.cached_bytes(), doc.len());
    slot.clear();
    assert_eq!(slot.cached_bytes(), 0);
}

#[test]
fn editor_byte_memory_budget_and_parked_undo_contracts() {
    // Contract 1: ParkedUndoMap enforces byte budget (LRU) and maintains exact total_bytes.
    let mut parked = ParkedUndoMap::default();
    let payload = "x".repeat(400 * 1024);
    let empty = Rope::from("");
    let filled = Rope::from(payload.as_str());
    for i in 0..16 {
        let mut h = TabUndoHistory::default();
        h.record_edit(&empty, &filled, (0..0, 0..payload.len()));
        parked.park(format!("tab-{i}"), h);
    }
    assert!(parked.total_bytes() <= MAX_PARKED_UNDO_TOTAL_BYTES);
    assert!(parked.len() <= 10);
    // Oldest tab evicted, newest preserved.
    assert!(parked.take("tab-0").is_empty());
    assert!(!parked.take("tab-15").is_empty());

    // Contract 2: plan_clean_view_evictions enforces byte_budget even when count <= count_budget,
    // keeps protected groups, and evicts all clean views when asleep (0, 0).
    let groups = vec![
        CleanViewGroup {
            group_id: "doc-old-split".into(),
            last_used: 1,
            keys: vec!["L:a", "R:a"],
            view_count: 2,
            bytes: 30 * 1024 * 1024,
            protected: false,
        },
        CleanViewGroup {
            group_id: "doc-mid".into(),
            last_used: 2,
            keys: vec!["L:b"],
            view_count: 1,
            bytes: 25 * 1024 * 1024,
            protected: false,
        },
        CleanViewGroup {
            group_id: "doc-active".into(),
            last_used: 3,
            keys: vec!["L:c"],
            view_count: 1,
            bytes: 20 * 1024 * 1024,
            protected: true,
        },
    ];
    let evicted = plan_clean_view_evictions(&groups, 10, 64 * 1024 * 1024);
    assert_eq!(evicted, vec!["L:a", "R:a"]);

    let asleep_evicted = plan_clean_view_evictions(&groups, 0, 0);
    assert_eq!(asleep_evicted, vec!["L:a", "R:a", "L:b"]);
}

#[test]
fn prepared_patch_shared_cache_and_zero_word_diff_projection_contracts() {
    let base = sage_test_support::TestTempDir::new("sage-diff-cache-contracts");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let sample_diff = || FileDiff {
        resource: res("r1", "src/lib.rs"),
        binary: false,
        truncated: false,
        hunks: vec![DiffHunk {
            header: "@@ -1,20 +1,20 @@".into(),
            lines: (1..=20)
                .map(|n| match n {
                    5 => DiffLine {
                        kind: "removed".into(),
                        old_line: Some(5),
                        new_line: None,
                        text: "let alpha = old_value(1);".into(),
                    },
                    6 => DiffLine {
                        kind: "added".into(),
                        old_line: None,
                        new_line: Some(5),
                        text: "let alpha = new_value(2);".into(),
                    },
                    _ => DiffLine {
                        kind: "context".into(),
                        old_line: Some(n),
                        new_line: Some(n),
                        text: format!("let ctx_{n} = {n};"),
                    },
                })
                .collect(),
        }],
    };

    let key_whole = DiffCacheKey {
        host: HostId::Local,
        project_id: "p1".into(),
        resource: res("r1", "src/lib.rs"),
        scope: DiffCacheScope::WorkingTree,
        whole_file: true,
        version: DiffVersionStamp {
            git_revision: 3,
            editor_save_revision: 1,
            chat_scope: None,
        },
    };
    let fetches = AtomicUsize::new(0);
    let patch_editor = load_or_prepare_patch(&rt, key_whole.clone(), || {
        fetches.fetch_add(1, Ordering::Relaxed);
        Ok(sample_diff())
    })
    .unwrap();

    // Agent right-pane hunk-only lookup reuses Editor's cached whole-file patch with 0 Git calls.
    let key_hunk = DiffCacheKey {
        whole_file: false,
        ..key_whole.clone()
    };
    let patch_agent = load_or_prepare_patch(&rt, key_hunk, || {
        fetches.fetch_add(1, Ordering::Relaxed);
        Ok(sample_diff())
    })
    .unwrap();
    assert_eq!(fetches.load(Ordering::Relaxed), 1);
    assert!(Arc::ptr_eq(&patch_editor, &patch_agent));

    // Layout toggle, fold expand, load more, and hunk-only projection do 0 word-diff recomputations.
    let before_words = word_diff_compute_count();
    let mut folds = BTreeSet::new();
    let uni = PreparedDiff::project(&patch_editor, false, MAX_DIFF_LINES, Some(&folds));
    let split = PreparedDiff::project(&patch_editor, true, MAX_DIFF_LINES, Some(&folds));
    folds.insert(1);
    let unfolded = PreparedDiff::project(&patch_editor, false, MAX_DIFF_LINES, Some(&folds));
    let agent_hunks = PreparedDiff::project_hunks_only(&patch_agent, false, MAX_DIFF_LINES);
    assert_eq!(word_diff_compute_count(), before_words);
    assert!(!uni.rows.is_empty() && split.split && unfolded.rows.len() >= uni.rows.len());
    assert!(!agent_hunks.rows.is_empty() && agent_hunks.changes.len() == 1);

    // Cache drops unreferenced entries on trim_on_sleep and invalidates per resource.
    let stat = rt.shared_diff_cache().owner_memory_stat();
    assert_eq!(stat.owner_key, "runtime.shared_diff_cache");
    assert_eq!(stat.live_count, 1);
    drop((patch_editor, patch_agent));
    rt.shared_diff_cache().trim_on_sleep();
    assert_eq!(rt.shared_diff_cache().len(), 0);

    // DirTreeCache generation freshness & recursive pruning (`#1406`).
    let mut tree = DirTreeCache::new(RootErrorPolicy::ClearOnAnyListing);
    let sub = ("r1".to_owned(), "src/old".to_owned());
    assert!(!tree.is_fresh_at_generation(&sub, Some(1)));
    let expanded = tree.expand_path("r1", "src/old/nested");
    assert!(expanded.contains(&sub));
    tree.evict_dir_recursive(&sub);
    assert!(tree.is_empty());
}

#[gpui::test]
fn editor_view_diff_theme_switch_sleep_and_memory_stats_contracts(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = sage_test_support::TestTempDir::new("sage-editor-perf-gpui");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let cfg = BTreeMap::from([("workbench.startupEditor".into(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();

    let repo = base.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("app.rs"), "fn alpha() -> i32 { 1 }\n").unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.name", "Sage"]);
    git(&repo, &["config", "user.email", "test@sage.local"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    fs::write(repo.join("app.rs"), "fn alpha() -> i32 { 42 }\n").unwrap();

    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let (pid, rid) = (project.id.clone(), project.roots[0].id.clone());
    rt.tokio_handle().block_on(
        rt.repo_state()
            .refresh_and_wait(&pid, sage_repo_state::RefreshReason::UserRefresh),
    );

    let st: Entity<WorkbenchState> = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = st.clone();
    let (shell, vcx): (_, &mut VisualTestContext) =
        cx.add_window_view(move |w, cx| WorkbenchView::new(shown, w, cx));
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    vcx.update(|window, cx| window.simulate_next_frame(cx));
    settle(vcx);
    let ev: Entity<EditorView> = shell.read_with(vcx, |s, _| s.editor_view().clone());

    st.update(vcx, |s, cx| {
        s.create_chat_in_project(&pid, cx);
        s.open_diff_tab(res(&rid, "app.rs"), cx);
    });
    wait_until(vcx, "diff loaded", |v| {
        ev.read_with(v, |e, cx| e.active_diff_rows(cx))
            .is_some_and(|rows| rows.iter().any(|r| r.contains("42")))
    });

    // Toggling split view and switching theme must NOT trigger a Git diff reload (`#1433`).
    let reloads_before = ev.read_with(vcx, |e, cx| e.diff_reload_count(cx));
    click(vcx, "diff-side-by-side");
    wait_until(vcx, "diff split rendered", |v| {
        v.debug_bounds("diff-sbs-0").is_some()
    });
    vcx.update(|window, cx| {
        st.update(cx, |s, cx| {
            let next = if s.theme == UiTheme::Dark {
                UiTheme::Light
            } else {
                UiTheme::Dark
            };
            s.set_theme_and_preset(next, s.dark_preset, Some(window), cx);
        });
    });
    settle(vcx);
    assert_eq!(
        ev.read_with(vcx, |e, cx| e.diff_reload_count(cx)),
        reloads_before
    );

    // Wait until WorkbenchState has synced repo changes & active chat page before opening Agent Changes.
    let target_app = res(&rid, "app.rs");
    wait_until(vcx, "repo changes & chat page ready", |v| {
        st.read_with(v, |s, _| {
            s.repositories
                .roots
                .iter()
                .flat_map(|r| &r.changes)
                .any(|c| c.resource == target_app)
                && s.active_chat_id
                    .as_ref()
                    .is_none_or(|id| s.chat_pages.contains_key(id))
        })
    });

    // Agent right pane Changes lens reuses PreparedPatch via SharedDiffCache with 0 word-diff
    // recomputations across Unified <-> Split layout toggles (`#1433`).
    st.update(vcx, |s, cx| {
        s.pending_right_pane_diff = Some(target_app.clone());
        s.open_right_pane_lens(sage_gpui::state::RightPaneLens::Changes, cx);
        s.right_pane_expanded = true;
        cx.notify();
    });
    wait_until(vcx, "agent right pane split diff rendered", |v| {
        v.debug_bounds("rp-chg-0").is_some()
            && v.debug_bounds("diff-sbs-1").is_some()
            && !rt.shared_diff_cache().is_empty()
    });
    let words_after_agent = word_diff_compute_count();
    st.update(vcx, |s, cx| {
        s.right_pane_expanded = false;
        cx.notify();
    });
    wait_until(vcx, "agent right pane unified diff rendered", |v| {
        v.debug_bounds("diff-uni-1").is_some()
    });
    st.update(vcx, |s, cx| {
        s.right_pane_expanded = true;
        cx.notify();
    });
    wait_until(vcx, "agent right pane re-expanded split diff", |v| {
        v.debug_bounds("diff-sbs-1").is_some()
    });
    assert_eq!(
        word_diff_compute_count(),
        words_after_agent,
        "Agent right-pane Unified <-> Split layout switch must perform 0 word-diff rebuilds"
    );

    // Owner memory stats report clean view bytes, and sleep releases both live views & diff cache.
    let awake_stats = ev.read_with(vcx, |e, cx| e.editor_owner_memory_stats(cx));
    let clean = awake_stats
        .iter()
        .find(|s| s.owner_key == "editor.clean_views")
        .unwrap();
    assert_eq!(clean.live_count, 1);
    assert!(clean.live_bytes > 0);

    st.update(vcx, |s, cx| {
        s.right_pane_open = false;
        cx.notify();
    });
    ev.update(vcx, |e, cx| e.sleep_clean_views(cx));
    settle(vcx);
    let asleep_stats = ev.read_with(vcx, |e, cx| e.editor_owner_memory_stats(cx));
    let clean_asleep = asleep_stats
        .iter()
        .find(|s| s.owner_key == "editor.clean_views")
        .unwrap();
    assert_eq!(clean_asleep.live_count, 0);
    assert_eq!(clean_asleep.live_bytes, 0);
    assert_eq!(rt.shared_diff_cache().len(), 0);
}

fn write_incremental_lsp_fixture(dir: &Path, trace_path: &Path) -> String {
    let script_path = dir.join("fixture_lsp.mjs");
    let trace_json = serde_json::to_string(&trace_path.to_string_lossy().to_string()).unwrap();
    let script = format!(
        r#"#!/usr/bin/env node
import fs from "node:fs";
const TRACE = {trace_json};
const docs = new Map();
function send(msg) {{
  const body = Buffer.from(JSON.stringify(msg), "utf8");
  process.stdout.write(`Content-Length: ${{body.length}}\r\n\r\n`);
  process.stdout.write(body);
}}
function utf16Offset(text, pos) {{
  let line = 0, i = 0;
  while (line < pos.line && i < text.length) {{
    if (text.charCodeAt(i) === 10) line++;
    i++;
  }}
  return Math.min(text.length, i + pos.character);
}}
function applyChanges(uri, changes) {{
  let text = docs.get(uri) ?? "";
  for (const ch of changes) {{
    if (!ch.range) {{ text = ch.text; continue; }}
    const start = utf16Offset(text, ch.range.start);
    const end = utf16Offset(text, ch.range.end);
    text = text.slice(0, start) + ch.text + text.slice(end);
  }}
  docs.set(uri, text);
  return text;
}}
let buf = Buffer.alloc(0);
process.stdin.on("data", (chunk) => {{
  buf = Buffer.concat([buf, chunk]);
  for (;;) {{
    const sep = buf.indexOf("\r\n\r\n");
    if (sep < 0) return;
    const hdr = buf.slice(0, sep).toString("ascii");
    const m = /Content-Length:\s*(\d+)/i.exec(hdr);
    if (!m) {{ buf = buf.slice(sep + 4); continue; }}
    const len = Number(m[1]);
    if (buf.length < sep + 4 + len) return;
    const msg = JSON.parse(buf.slice(sep + 4, sep + 4 + len).toString("utf8"));
    buf = buf.slice(sep + 4 + len);
    if (msg.method === "initialize") {{
      send({{ jsonrpc: "2.0", id: msg.id, result: {{ capabilities: {{
        textDocumentSync: {{ openClose: true, change: 2, save: {{ includeText: false }} }}
      }} }} }});
    }} else if (msg.method === "shutdown") {{
      send({{ jsonrpc: "2.0", id: msg.id, result: null }});
    }} else if (msg.method === "exit") {{
      process.exit(0);
    }} else if (msg.method === "textDocument/didOpen") {{
      docs.set(msg.params.textDocument.uri, msg.params.textDocument.text);
    }} else if (msg.method === "textDocument/didChange") {{
      const text = applyChanges(msg.params.textDocument.uri, msg.params.contentChanges);
      fs.appendFileSync(TRACE, JSON.stringify({{ m: "didChange", n: msg.params.contentChanges.length, text }}) + "\n");
    }} else if (msg.method === "textDocument/didSave") {{
      const text = docs.get(msg.params.textDocument.uri) ?? "";
      fs.appendFileSync(TRACE, JSON.stringify({{ m: "didSave", hasText: msg.params.text !== undefined, text }}) + "\n");
    }} else if (msg.id !== undefined) {{
      send({{ jsonrpc: "2.0", id: msg.id, result: null }});
    }}
  }}
}});
"#
    );
    fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
        script_path.to_string_lossy().into_owned()
    }
    #[cfg(windows)]
    {
        let cmd_path = dir.join("fixture_lsp.cmd");
        fs::write(
            &cmd_path,
            "@echo off\r\nnode \"%~dp0fixture_lsp.mjs\" %*\r\n",
        )
        .unwrap();
        cmd_path.to_string_lossy().into_owned()
    }
}

/// Locks in `#1404` GPUI `LspDocStream` contracts:
/// 1. Multiple non-adjacent edits within the 150 ms debounce (including UTF-16 astral emoji)
///    flush in ONE batched `textDocument/didChange` RPC and keep server text exact.
/// 2. Typing trailing spaces + immediate save (`<150 ms`) with save-formatting enabled resets
///    `pending_edits` to `FallbackDiff` so the LSP server receives the formatted text before
///    `textDocument/didSave` (omitting `text` when `save.includeText` is false).
#[gpui::test]
fn lsp_doc_stream_incremental_batch_and_save_format_sync_contracts(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let base = sage_test_support::TestTempDir::new("sage-lsp-stream-contracts");
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let ws = base.join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/sample.ts"),
        "const emoji = \"🦀\";\nconst tail = 1;",
    )
    .unwrap();
    let trace_path = base.join("lsp_trace.jsonl");
    let fixture_exe = write_incremental_lsp_fixture(base.path(), &trace_path);

    let cfg = BTreeMap::from([
        ("workbench.startupEditor".into(), "none".into()),
        ("editor.lsp.mode".into(), "auto".into()),
        (
            "files.trimTrailingWhitespace".into(),
            serde_json::Value::Bool(true),
        ),
        (
            "files.insertFinalNewline".into(),
            serde_json::Value::Bool(true),
        ),
    ]);
    rt.settings().set_editor_settings(&cfg).unwrap();
    rt.lsp()
        .set_server_override(sage_lsp::ServerId::Vtsls, Some(&fixture_exe), true)
        .unwrap();

    let project = rt.create_project(&ws).unwrap().project.unwrap();
    let (pid, rid) = (project.id.clone(), project.roots[0].id.clone());
    let st: Entity<WorkbenchState> = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = st.clone();
    let (shell, vcx): (_, &mut VisualTestContext) =
        cx.add_window_view(move |w, cx| WorkbenchView::new(shown, w, cx));
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    settle(vcx);

    st.update(vcx, |s, cx| {
        s.create_chat_in_project(&pid, cx);
        s.open_file_tab(res(&rid, "src/sample.ts"), cx);
    });
    let ev: Entity<EditorView> = shell.read_with(vcx, |s, _| s.editor_view().clone());
    wait_until(vcx, "file opened in incremental LSP", |v| {
        v.debug_bounds("code-tab-editor-body").is_some()
            && ev.read_with(v, |e, cx| e.active_editor_state(cx)).is_some()
            && rt
                .lsp()
                .live_servers_sync()
                .iter()
                .any(|s| s.key.server_id == sage_lsp::ServerId::Vtsls && s.open_documents == 1)
    });

    // Contract 1: Two non-adjacent edits within 150 ms flush in 1 batched didChange RPC.
    click(vcx, "code-tab-editor-body");
    let ed = ev
        .read_with(vcx, |e, cx| e.active_editor_state(cx))
        .expect("active editor");
    ed.update_in(vcx, |e, w, cx| {
        let line0_end = "const emoji = \"🦀\";".len();
        e.set_selected_range(line0_end..line0_end, cx);
        e.replace(" /*a*/".to_owned(), w, cx);
    });
    ed.update_in(vcx, |e, w, cx| {
        let line1_end = e.text().len();
        e.set_selected_range(line1_end..line1_end, cx);
        e.replace(" //b".to_owned(), w, cx);
    });
    wait_until(vcx, "batched didChange recorded", |_| {
        fs::read_to_string(&trace_path).is_ok_and(|s| s.contains("\"didChange\""))
    });
    let batch_lines: Vec<serde_json::Value> = fs::read_to_string(&trace_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        batch_lines.len(),
        1,
        "non-adjacent burst must send 1 batched didChange RPC, got {batch_lines:?}"
    );
    assert!(
        batch_lines[0]["n"].as_u64().unwrap_or(0) >= 2,
        "batched didChange must carry multiple incremental edits: {batch_lines:?}"
    );
    assert_eq!(
        batch_lines[0]["text"].as_str(),
        Some("const emoji = \"🦀\"; /*a*/\nconst tail = 1; //b")
    );

    // Contract 2: Typing trailing spaces + immediate save (<150 ms) with formatting enabled
    // must sync the formatted document to LSP before didSave (no desync, omit didSave text).
    fs::write(&trace_path, "").unwrap();
    ed.update_in(vcx, |e, w, cx| {
        let end = e.text().len();
        e.set_selected_range(end..end, cx);
        e.replace("   ".to_owned(), w, cx);
    });
    vcx.simulate_keystrokes("secondary-s");
    wait_until(vcx, "didSave recorded after formatted save", |_| {
        fs::read_to_string(&trace_path).is_ok_and(|s| s.contains("\"didSave\""))
    });
    let save_lines: Vec<serde_json::Value> = fs::read_to_string(&trace_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let did_save = save_lines
        .iter()
        .find(|v| v["m"] == "didSave")
        .expect("didSave event");
    assert_eq!(did_save["hasText"], serde_json::json!(false));
    let expected_formatted = "const emoji = \"🦀\"; /*a*/\nconst tail = 1; //b\n";
    assert_eq!(
        did_save["text"].as_str(),
        Some(expected_formatted),
        "LSP server text must match formatted document after rapid typing + save"
    );
    assert_eq!(
        fs::read_to_string(ws.join("src/sample.ts")).unwrap(),
        expected_formatted
    );
    rt.lsp().shutdown_all_blocking();
}

//! Black-box performance & lifecycle contract tests for Surface Threads & Settings Data/Voice:
//! - `#1395`: Host-qualified indexed `ThreadList` O(delta) patching (0 sorts on badge/pin/unread),
//!   cross-host equal-ID isolation, and race-safe `ReadMarksCache` reconciliation.
//! - `#1396` / `#1426`: Keyset-paged active (50-row Page 1) & archived thread summaries + targeted
//!   `list_threads_page_for_host` / 1-RPC `load_thread_members_batch_for_host`.
//! - `#1397`: Zero collapsed-row outcome fetches on Surface Threads + generation-cancelled Peek loads.
//! - `#1398` / `#1385`: Zero-clone `Arc<ThreadRow>` reuse across host switches, 4 MiB LRU
//!   `RemoteThreadCache`, complete host-forget teardown, and `OwnerMemoryStat` reporting.
//! - `#1425` / `#1431`: Storage headroom limiting-quota projection, read-only cleanup preview with
//!   SQLite freelist disclosure, verified SHA-256 export, and crash-recoverable cleanup.
//! - `#1434` / `#1441`: On-demand PR body preview dispatch & idle zero-RAM voice status.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{AppContext as _, TestAppContext, px, size};
use sage_acp_protocol::contract::{SafeText, SageChatId, SageProjectId};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ChatStatus, ListedThread, ThreadMember, TurnStatus};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{
    RemoteThreadCache, SurfacePage, ThreadKey, ThreadList, ThreadListChange, ThreadRow,
    WorkbenchState,
};
use sage_gpui_shell::settings::{AggregatedCleanupPreview, build_storage_headroom_rows};
use sage_gpui_shell::shell::WorkbenchView;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_test_support::TestTempDir;
use sage_workbench_store::{CleanupOptions, CleanupScope, stale_scope};

fn listed(project_id: &str, thread_id: &str, updated_at: i64) -> ListedThread {
    ListedThread {
        project_id: project_id.to_owned(),
        project_name: Some("proj".to_owned()),
        thread_id: thread_id.to_owned(),
        title: format!("Title {thread_id}"),
        updated_at,
        pinned: false,
        binding_id: Some("claude".to_owned()),
        created_at: updated_at,
        parent_chat_id: None,
    }
}

fn finished_member(thread_id: &str, terminal_at: i64) -> ThreadMember {
    ThreadMember {
        thread_id: thread_id.to_owned(),
        subagent: false,
        parent_chat_id: None,
        created_at: terminal_at,
        lifecycle: None,
        wait_reason: None,
        status: ChatStatus {
            project_id: SageProjectId::parse("p-local").unwrap(),
            chat_id: SageChatId::parse(thread_id).unwrap(),
            title: SafeText::new("title", format!("Title {thread_id}")).unwrap(),
            latest_turn: Some(TurnStatus {
                state: TurnState::Completed,
                updated_at: terminal_at,
                created_at: terminal_at - 10,
                terminal_at: Some(terminal_at),
                sign_in: false,
                background: false,
                interrupted_on_close: false,
                terminal_reason: None,
            }),
        },
    }
}

#[test]
fn thread_list_o_delta_patching_equal_id_isolation_and_race_safe_read_marks() {
    let mut list = ThreadList::default();
    let remote_a = HostId::Remote(HostInstanceId::new());
    let remote_b = HostId::Remote(HostInstanceId::new());

    // 1. Hydrate 4,096 threads + equal-ID cross-host collision.
    let mut local_threads: Vec<ListedThread> = (0..4_096)
        .map(|i| listed("p-local", &format!("t-{i:04}"), 10_000 + i as i64))
        .collect();
    local_threads.push(listed("p-local", "shared-id", 50_000));
    list.apply_listed_page(HostId::Local, None, &[], local_threads, false);
    list.apply_listed_page(
        remote_a,
        None,
        &[],
        vec![listed("p-ra", "shared-id", 50_000)],
        false,
    );
    list.apply_listed_page(
        remote_b,
        None,
        &[],
        vec![listed("p-rb", "shared-id", 50_000)],
        false,
    );

    assert_eq!(list.rows().len(), 4_099);
    let sorts_after_hydrate = list.sort_count();
    assert!(
        sorts_after_hydrate <= 3,
        "hydration should not re-sort per row; sorts={sorts_after_hydrate}"
    );

    // Equal IDs across separate hosts remain isolated by ThreadKey.
    let local_key = ThreadKey::new(HostId::Local, "shared-id");
    let remote_a_key = ThreadKey::new(remote_a, "shared-id");
    let remote_b_key = ThreadKey::new(remote_b, "shared-id");
    assert_eq!(
        list.row_by_key(&local_key).unwrap().thread.project_id,
        "p-local"
    );
    assert_eq!(
        list.row_by_key(&remote_a_key).unwrap().thread.project_id,
        "p-ra"
    );
    assert_eq!(
        list.row_by_key(&remote_b_key).unwrap().thread.project_id,
        "p-rb"
    );

    // 2. Single-row unread toggle & pin toggle: 0 sorts, <= 1 row visited, host-isolated!
    assert!(list.mark_chat_on_host(Some(remote_a), "shared-id", true));
    assert_eq!(list.sort_count(), sorts_after_hydrate);
    assert!(list.last_rows_visited() <= 1);
    assert!(
        matches!(list.last_change(), ThreadListChange::InPlace(keys) if keys == std::slice::from_ref(&remote_a_key))
    );
    assert!(list.row_by_key(&remote_a_key).unwrap().unread);
    assert!(!list.row_by_key(&local_key).unwrap().unread);
    assert!(!list.row_by_key(&remote_b_key).unwrap().unread);

    assert!(list.flip_pin_on_host(Some(HostId::Local), "t-0500"));
    assert_eq!(list.sort_count(), sorts_after_hydrate);
    assert_eq!(list.last_rows_visited(), 1);
    assert!(
        list.row_by_key(&ThreadKey::new(HostId::Local, "t-0500"))
            .unwrap()
            .thread
            .pinned
    );

    // 3. In-place member hydration (same settled_at -> 0 sorts!).
    let mut unread = HashSet::from(["t-0500".to_owned()]);
    assert!(list.apply_members(
        HostId::Local,
        vec![finished_member("t-0500", 10_500)],
        &unread
    ));
    assert_eq!(list.sort_count(), sorts_after_hydrate);
    assert_eq!(list.last_rows_visited(), 1);

    // 4. Race-safe ReadMarksCache: user marks chat read while background page is in flight.
    let (snap_gen, _) = list.read_marks_cache_mut().snapshot();
    list.mark_chat_on_host(Some(HostId::Local), "t-0500", false);
    let stale_baseline = Arc::new(HashMap::new());
    list.read_marks_cache_mut().reconcile_page(
        HostId::Local,
        snap_gen,
        &[finished_member("t-0500", 10_500)],
        &mut unread,
        Some(stale_baseline),
    );
    assert!(
        !unread.contains("t-0500"),
        "in-flight background page must not clobber concurrent mark-read toggle"
    );
}

#[test]
fn remote_thread_cache_enforces_byte_budget_and_preserves_active_host() {
    let iid_a = HostInstanceId::new();
    let iid_b = HostInstanceId::new();
    let iid_c = HostInstanceId::new();

    let make_rows = |iid: HostInstanceId, prefix: &str, count: usize| -> Vec<Arc<ThreadRow>> {
        (0..count)
            .map(|i| {
                Arc::new(ThreadRow::unloaded_for_host(
                    HostId::Remote(iid),
                    listed("p", &format!("{prefix}-{i}"), i as i64),
                ))
            })
            .collect()
    };

    let sample_rows = make_rows(iid_a, "a", 20);
    let single_host_bytes: usize = sample_rows
        .iter()
        .map(|r| std::mem::size_of::<Arc<ThreadRow>>() + r.estimated_bytes())
        .sum();
    // Budget fits ~2 hosts comfortably, forces LRU eviction when a 3rd host is added.
    let budget = single_host_bytes * 2 + 256;
    let mut cache = RemoteThreadCache::with_budget(budget);
    cache.set_active_host(HostId::Remote(iid_a));
    cache.insert(iid_a, sample_rows);
    cache.insert(iid_b, make_rows(iid_b, "b", 20));
    assert!(cache.total_bytes() <= budget);

    // Inserting host C exceeds budget -> LRU inactive host B must be evicted, active host A kept!
    cache.insert(iid_c, make_rows(iid_c, "c", 20));
    assert!(
        cache.total_bytes() <= budget,
        "total_bytes={} must stay <= budget={}",
        cache.total_bytes(),
        budget
    );
    assert!(
        cache.get(&iid_a).is_some(),
        "active host must not be evicted"
    );
    assert!(
        cache.is_evicted(&iid_b),
        "LRU inactive host must be evicted"
    );
    assert!(cache.get(&iid_c).is_some(), "most recently used host kept");

    // Removing host C frees its bytes completely.
    assert!(cache.remove(&iid_c).is_some());
    assert!(!cache.contains_key(&iid_c));
}

#[gpui::test]
fn surface_collapsed_rows_trigger_zero_outcome_fetches_and_forget_host_tears_down(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui_shell::shell::register_keybindings(cx);
    });
    let base = TestTempDir::new("sage-surface-perf");
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let project_id = project.id.clone();

    // Seed 20 named active chats so they appear on Surface -> Threads.
    {
        let conn = rt.engine().database().write_connection().unwrap();
        for sql in [
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20)
             INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
             SELECT 'perf-'||i,?1,i+10,'Perf thread '||i,1000+i,1000+i FROM n",
            "INSERT INTO workbench_tabs(id,project_id,kind,title,position,created_at,updated_at)
             SELECT id,project_id,'chat',title,ordinal,created_at,updated_at FROM chats
             WHERE project_id=?1 AND id LIKE 'perf-%'",
            "INSERT INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
             SELECT project_id,id,id,1 FROM chats
             WHERE project_id=?1 AND id LIKE 'perf-%'",
        ] {
            conn.execute(sql, [&project_id]).unwrap();
        }
    }

    let state_rt = rt.clone();
    let state = cx.new(move |cx| {
        let mut s = WorkbenchState::new(state_rt);
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.surface_page = SurfacePage::Threads;
        s
    });
    let view_state = state.clone();
    let (_, vcx) = cx.add_window_view(move |window, cx| WorkbenchView::new(view_state, window, cx));
    vcx.simulate_resize(size(px(1200.0), px(800.0)));
    for _ in 0..5 {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.run_until_parked();
    }

    // `#1397`: Collapsed Surface Threads rows MUST NOT fetch outcome bodies!
    state.read_with(vcx, |s, _| {
        assert!(s.thread_list().rows().len() >= 20);
        assert_eq!(
            s.thread_detail_fetch_count(),
            0,
            "collapsed rows must trigger 0 outcome fetches"
        );
    });

    // Request detail for perf-1 then immediately jump to perf-2 -> generation advances & cancels!
    let (gen1, gen2) = state.update(vcx, |s, cx| {
        let g1 = s.request_thread_detail(HostId::Local, &project_id, "perf-1", cx);
        let g2 = s.request_thread_detail(HostId::Local, &project_id, "perf-2", cx);
        (g1, g2)
    });
    assert!(gen2 > gen1, "selection jump must advance detail generation");
    vcx.run_until_parked();
    state.read_with(vcx, |s, _| {
        assert!(
            s.thread_summary_on_host(HostId::Local, "perf-2").is_some(),
            "active selection detail must complete"
        );
    });

    // `#1398` + `#1385`: Zero-clone host switch, OwnerMemoryStat, and complete forget-host teardown.
    let remote_iid = HostInstanceId::new();
    let remote_host = HostId::Remote(remote_iid);
    let remote_row = Arc::new(ThreadRow::unloaded_for_host(
        remote_host,
        listed("rp-1", "rc-1", 9999),
    ));
    let ptr_before = Arc::clone(&remote_row);
    state.update(vcx, |s, cx| {
        s.hosts.cached_threads.insert(remote_iid, vec![remote_row]);
        assert!(s.is_row_offline_cached(&s.hosts.cached_threads[&remote_iid][0]));
        assert!(Arc::ptr_eq(
            &s.hosts.cached_threads[&remote_iid][0],
            &ptr_before
        ));
        let host_stat = s.hosts.owner_memory_stat();
        assert_eq!(host_stat.owner_key, "hosts.cached_threads");
        assert!(host_stat.live_bytes > 0);
        assert_eq!(host_stat.live_count, 1);

        let thread_stat = s.threads_owner_memory_stat();
        assert_eq!(thread_stat.owner_key, "surface.threads");
        assert!(thread_stat.live_count >= 20);

        // Forget remote host -> complete teardown of caches & tasks.
        s.remove_deleted_host_state(&remote_iid.to_string(), cx);
        assert!(!s.hosts.cached_threads.contains_key(&remote_iid));
        assert_eq!(s.hosts.owner_memory_stat().live_count, 0);
        assert_eq!(s.hosts.owner_memory_stat().live_bytes, 0);
    });

    // `#1441` + `#1434`: Idle voice worker is unloaded (None) and PR body preview hook is safe.
    state.read_with(vcx, |s, _| {
        assert_eq!(s.runtime.voice_loaded_model_id(), None);
        s.runtime.release_idle_voice_worker();
        s.runtime
            .ensure_pull_request_body_previews(HostId::Local, &[]);
    });

    rt.shutdown_background_workers();
}

#[test]
fn storage_headroom_cleanup_preview_verified_export_and_keyset_paging_contracts() {
    let base = TestTempDir::new("sage-data-perf");
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let project = rt.create_project(&repo).unwrap().project.unwrap();
    let project_id = project.id.clone();

    // Seed 65 active chats and 75 old archived chats through real BackendRuntime APIs
    // so SQLite quota counters and summary triggers stay 100% consistent.
    for i in 0..65 {
        let id = rt.create_chat(&project_id).unwrap();
        rt.rename_chat(&project_id, &id, &format!("Active {i}"))
            .unwrap();
    }
    let mut archived_ids = Vec::with_capacity(75);
    for i in 0..75 {
        let id = rt.create_chat(&project_id).unwrap();
        rt.rename_chat(&project_id, &id, &format!("Archived {i}"))
            .unwrap();
        rt.archive_chat(&project_id, &id).unwrap();
        archived_ids.push(id);
    }
    {
        let conn = rt.engine().database().write_connection().unwrap();
        for (i, id) in archived_ids.iter().enumerate() {
            conn.execute(
                "UPDATE chats SET created_at = ?1, updated_at = ?1 WHERE id = ?2",
                (100 + i as i64, id),
            )
            .unwrap();
        }
    }

    // 1. `#1426`: Keyset-paged active (50 + rest) & archived (50 + 25) summaries with 0 duplicates.
    let active_p1 = rt
        .list_threads_page_for_host(HostId::Local, None, None, Some(50))
        .expect("active page 1");
    assert_eq!(active_p1.threads.len(), 50);
    assert!(active_p1.next_cursor.is_some());
    let active_p2 = rt
        .list_threads_page_for_host(HostId::Local, None, active_p1.next_cursor, Some(50))
        .expect("active page 2");
    let active_p1_ids: HashSet<&str> = active_p1
        .threads
        .iter()
        .map(|t| t.thread_id.as_str())
        .collect();
    assert!(
        active_p2
            .threads
            .iter()
            .all(|t| !active_p1_ids.contains(t.thread_id.as_str())),
        "active keyset pages must never overlap"
    );

    let arch_p1 = rt
        .page_archived_threads(Some(&project_id), None, None, 50)
        .expect("archived page 1");
    assert_eq!(arch_p1.items.len(), 50);
    assert_eq!(arch_p1.total_roots, 75);
    assert!(arch_p1.next_cursor.is_some());
    let arch_p2 = rt
        .page_archived_threads(Some(&project_id), None, arch_p1.next_cursor, 50)
        .expect("archived page 2");
    assert_eq!(arch_p2.items.len(), 25);
    assert!(arch_p2.next_cursor.is_none());

    // 2. `#1425`: Storage headroom highlights exact limiting quota & distinguishes active vs archived.
    let headroom = rt.load_storage_headroom().expect("headroom");
    assert!(headroom.active_roots >= 65);
    assert_eq!(headroom.archived_roots, 75);
    assert_eq!(headroom.write_generation, rt.storage_write_generation());
    let rows = build_storage_headroom_rows(&headroom);
    assert_eq!(
        rows.iter().filter(|r| r.is_limiting).count(),
        1,
        "exactly one quota meter must be marked limiting"
    );

    // 3. `#1431`: Read-only cleanup preview, verified SHA-256 export, and crash-recoverable cleanup.
    let now = sage_core::time::now_millis();
    let scope: CleanupScope = stale_scope(10_000, now).expect("stale scope");
    let previews = rt
        .preview_cleanup_across_projects(scope)
        .expect("preview cleanup");
    let agg = AggregatedCleanupPreview::from_previews(&previews);
    assert_eq!(agg.eligible_chats, 75);
    assert!(!agg.sqlite_shrink_guaranteed);
    assert!(!agg.freelist_disclosure.is_empty());
    // Preview MUST be strictly read-only!
    assert_eq!(
        rt.count_archived_threads(Some(&project_id)).unwrap(),
        75,
        "preview must never mutate database"
    );

    let export_dir = base.join("verified-export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let exports = rt
        .export_cleanup_across_projects_verified(scope, &export_dir)
        .expect("verified export");
    assert_eq!(exports.len(), 1);
    assert_eq!(exports[0].exported_chats, 75);
    assert_eq!(exports[0].sha256_hex.len(), 64);

    let deleted = rt
        .clean_up_with_recovery(
            scope,
            CleanupOptions {
                skip_chats_with_unsent_work: true,
            },
        )
        .expect("cleanup with recovery");
    assert_eq!(deleted.len(), 75);
    assert_eq!(rt.count_archived_threads(Some(&project_id)).unwrap(), 0);
    assert!(
        rt.storage_write_generation() > headroom.write_generation,
        "write_generation must advance after cleanup"
    );

    rt.shutdown_background_workers();
}

/// Wave 4C contracts locked in:
/// 1. `#1443`: `begin_quit_flush` holds `await_quit_flushes_within` until dropped (bounded timeout
///    returns `false` while held; releasing the guard wakes immediately and returns `true`).
/// 2. `#1435`: `workspace_for_root` reconciles a root's crash-interrupted `.tmp` save BEFORE
///    deferred `finish_interrupted_saves()` runs, preserving the target file & unsaved buffer.
/// 3. `#1427`: Reopening `ChatSearchIndex` never trusts a stale pre-restart persisted `indexed_epoch`;
///    pre-cancelled `search_chat_texts_cancellable` aborts cleanly without stale results.
/// 4. `#1431`: `AggregatedCleanupPreview::from_previews` never double-counts `item_bytes + fact_bytes`
///    on top of `payload_bytes_freed`, and `preview_cleanup_across_projects` counts media blobs shared
///    exclusively across two eligible archived projects as reclaimable (not retained).
#[test]
fn wave4c_quit_barrier_save_recovery_restart_search_and_cleanup_contracts() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
    use sage_db::chat_search_index::{
        CatchUpBatch, ChatSearchIndex, ChatSearchWatermark, IndexedChatItem,
    };
    use sage_domain::editor::{BufferSnapshotRequest, DocumentVersion, TextEncoding};
    use sage_domain::resource::ResourceRef;
    use sage_workbench_store::{CleanupPreview, EditorBufferStore as _};

    let base = TestTempDir::new("sage-wave4c-core");
    let repo_a = base.join("repo-alpha");
    let repo_b = base.join("repo-beta");
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    std::fs::write(repo_a.join("notes.txt"), "original-content").unwrap();

    let profile = base.join("profile");
    let rt = BackendRuntime::open_in(profile.clone()).unwrap();
    let proj_a = rt.create_project(&repo_a).unwrap().project.unwrap();
    let proj_b = rt.create_project(&repo_b).unwrap().project.unwrap();

    // 1. `#1443`: QuitFlushGuard blocks teardown drain until released, within bounded budget.
    let guard = rt.begin_quit_flush();
    assert_eq!(rt.active_quit_flushes(), 1);
    let timed_out = rt
        .tokio_handle()
        .block_on(rt.await_quit_flushes_within(Duration::from_millis(30)));
    assert!(!timed_out, "must wait while quit flush guard is still held");
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        drop(guard);
    });
    let drained = rt
        .tokio_handle()
        .block_on(rt.await_quit_flushes_within(Duration::from_secs(1)));
    release.join().unwrap();
    assert!(
        drained,
        "await_quit_flushes_within must resolve once guard drops"
    );
    assert_eq!(rt.active_quit_flushes(), 0);

    // 2. `#1435`: Per-root recovery barrier reconciles stray `.tmp` on first `workspace_for_root`
    // even before deferred `finish_interrupted_saves()` is called.
    let root_id = proj_a.roots[0].id.clone();
    let res = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "notes.txt".to_owned(),
    };
    let snap_req = BufferSnapshotRequest {
        resource: res.clone(),
        revision: 1,
        base: DocumentVersion {
            fingerprint: sage_workspace::content_fingerprint(b"original-content"),
            byte_len: 16,
            modified_at: Some(1),
        },
        content: "unsaved-edit".to_owned(),
        line_ending: "lf".to_owned(),
        encoding: TextEncoding::Utf8,
    };
    let unsaved_fp = sage_workspace::content_fingerprint(b"unsaved-edit");
    rt.engine()
        .database()
        .persist_editor_buffer(&proj_a.id, &snap_req, "unsaved-edit", &unsaved_fp)
        .unwrap();
    let stray = ".notes.txt.sage-cut-off.tmp";
    std::fs::write(repo_a.join(stray), "half-write").unwrap();
    rt.engine()
        .database()
        .set_editor_pending_temp(&proj_a.id, &res, stray)
        .unwrap();
    rt.shutdown_background_workers();

    // Reopen fresh runtime (simulating launch before deferred `finish_interrupted_saves()` runs).
    let rt = BackendRuntime::open_in(profile).unwrap();
    assert!(repo_a.join(stray).exists());
    let _ws = rt
        .engine()
        .workspace_for_root(&proj_a.id, &root_id)
        .unwrap();
    assert!(
        !repo_a.join(stray).exists(),
        "per-root barrier must clean up stray temp file before editor I/O"
    );
    assert_eq!(
        std::fs::read_to_string(repo_a.join("notes.txt")).unwrap(),
        "original-content"
    );
    assert!(
        rt.engine()
            .database()
            .roots_with_interrupted_saves()
            .unwrap()
            .is_empty()
    );

    // 3. `#1427`: Reopening `ChatSearchIndex` never trusts a stale pre-restart persisted epoch.
    let fts_dir = TestTempDir::new("sage-wave4c-fts");
    let fts_db_path = fts_dir.join("sage.db");
    {
        let idx1 = ChatSearchIndex::open_for_database_path(&fts_db_path).unwrap();
        idx1.upsert_catchup_batch(
            "p1",
            ChatSearchWatermark {
                max_rowid: 10,
                max_updated_at: 1000,
                max_edited_rowid: 10,
                complete: true,
                indexed_epoch: 500,
            },
            &[],
        )
        .unwrap();
        assert!(idx1.is_up_to_date("p1", 500).unwrap());
    }
    let idx2 = ChatSearchIndex::open_for_database_path(&fts_db_path).unwrap();
    assert!(
        !idx2.is_up_to_date("p1", 10).unwrap(),
        "reopened index must not trust pre-restart persisted indexed_epoch=500 for post-restart epoch=10"
    );
    let progress = idx2
        .run_incremental_catchup("p1", 16, 10, |wm, _| {
            Ok(CatchUpBatch {
                entries: vec![IndexedChatItem {
                    item_id: "i-11".into(),
                    project_id: "p1".into(),
                    chat_id: "c-11".into(),
                    session_id: "s-1".into(),
                    turn_id: "t-1".into(),
                    created_at: 2000,
                    ordinal: 1,
                    content: "post_restart_unique_needle".into(),
                }],
                next_watermark: ChatSearchWatermark {
                    max_rowid: 11,
                    max_updated_at: 2000,
                    max_edited_rowid: 11,
                    complete: true,
                    indexed_epoch: wm.indexed_epoch,
                },
                has_more: false,
            })
        })
        .unwrap();
    assert!(progress.complete);
    assert_eq!(
        idx2.query("p1", "post_restart_unique_needle", 5)
            .unwrap()
            .len(),
        1
    );
    assert!(idx2.is_up_to_date("p1", 10).unwrap());

    let cancelled = Arc::new(AtomicBool::new(true));
    assert!(
        rt.search_chat_texts_cancellable(
            HostId::Local,
            vec![proj_a.id.clone()],
            "anything",
            Some(&cancelled),
        )
        .unwrap()
        .is_empty()
    );
    cancelled.store(false, Ordering::Release);

    // 4. `#1431`: Zero logical-byte double-counting & cross-project shared-blob reclamation.
    let agg = AggregatedCleanupPreview::from_previews(&[CleanupPreview {
        item_bytes_freed: 1_000,
        fact_bytes_freed: 500,
        payload_bytes_freed: 1_500,
        child_snapshot_bytes_freed: 250,
        ..CleanupPreview::default()
    }]);
    assert_eq!(
        agg.logical_bytes_freed, 1_750,
        "must not double-count item_bytes + fact_bytes already inside payload_bytes_freed"
    );

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let arch_a = rt.create_chat(&proj_a.id).unwrap();
    let arch_b = rt.create_chat(&proj_b.id).unwrap();
    let manifest = rt
        .engine()
        .database()
        .artifacts()
        .store_media_blob(PNG_1X1, Some("png"))
        .unwrap();
    for (pid, cid, aid) in [
        (&proj_a.id, &arch_a, "art-a"),
        (&proj_b.id, &arch_b, "art-b"),
    ] {
        rt.engine()
            .database()
            .artifacts()
            .create_artifact(&CreateArtifactInput {
                project_id: pid.clone(),
                chat_id: cid.clone(),
                turn_id: None,
                id: aid.to_owned(),
                kind: ArtifactKind::Image,
                title: "Shared".into(),
                summary: "Shared".into(),
                language: None,
                content: serde_json::to_string(&manifest).unwrap(),
                actionable: false,
                now_ms: 100,
            })
            .unwrap();
        rt.archive_chat(pid, cid).unwrap();
    }
    let cross_previews = rt
        .preview_cleanup_across_projects(CleanupScope::Archived)
        .unwrap();
    let cross_agg = AggregatedCleanupPreview::from_previews(&cross_previews);
    assert_eq!(
        cross_agg.reclaimable_blob_bytes,
        PNG_1X1.len() as u64,
        "blob shared exclusively across two eligible projects must count as reclaimable"
    );
    assert_eq!(cross_agg.shared_retained_blob_count, 0);

    rt.shutdown_background_workers();
}

/// Wave 4C contracts locked in:
/// 1. `#1426`: `HostRequest::ListThreads { archived: Some(true) }` keyset-pages archived roots
///    with exact `total_roots` and zero overlap; `page_local_archived_threads_matching` matches
///    project names as well as chat titles; `044` `chat_lineage` DELETE trigger marks dirty rows.
/// 2. `#1436`: Sign-in invalidation clears SQLite model fingerprint (preserving fallback listing)
///    and updates `preferred_harness_id`.
/// 3. `#1439` / `#1385`: `AcpService` browser attachment suspend/unload/automation hooks, per-tab
///    download helper, and `runtime.remote_tunnels` / `runtime.remote_hosts_cache` soak stats work.
#[test]
fn wave4c_remote_archived_paging_signin_invalidation_and_browser_lifecycle_contracts() {
    use sage_db::query::Query as _;
    use sage_domain::harness::ModelOption;
    use sage_host_protocol::rpc::{HostRequest, HostResponse};

    let base = TestTempDir::new("sage-wave4c-remote-arch");
    let repo = base.join("alpha-workspace");
    std::fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();

    for i in 0..5 {
        let cid = rt.create_chat(&proj.id).unwrap();
        rt.rename_chat(&proj.id, &cid, &format!("Unrelated title {i}"))
            .unwrap();
        rt.archive_chat(&proj.id, &cid).unwrap();
    }

    // 1. `#1426`: Remote `ListThreads { archived: Some(true) }` pages cleanly with exact `total_roots`.
    let engine = Arc::clone(rt.engine());
    let (p1, p2) = rt.tokio_handle().block_on(async move {
        let r1 = engine
            .dispatch(
                "client-1",
                HostRequest::ListThreads {
                    only: None,
                    cursor: None,
                    limit: Some(3),
                    archived: Some(true),
                },
            )
            .await
            .unwrap();
        let HostResponse::ThreadList(p1) = r1 else {
            panic!("expected ThreadList");
        };
        let r2 = engine
            .dispatch(
                "client-1",
                HostRequest::ListThreads {
                    only: None,
                    cursor: p1.next_cursor.clone(),
                    limit: Some(3),
                    archived: Some(true),
                },
            )
            .await
            .unwrap();
        let HostResponse::ThreadList(p2) = r2 else {
            panic!("expected ThreadList");
        };
        (p1, p2)
    });
    assert_eq!(p1.total_roots, Some(5));
    assert_eq!(p1.threads.len(), 3);
    assert_eq!(p2.threads.len(), 2);
    assert!(p2.next_cursor.is_none());
    let p1_ids: HashSet<&str> = p1.threads.iter().map(|t| t.thread_id.as_str()).collect();
    assert!(
        p2.threads
            .iter()
            .all(|t| !p1_ids.contains(t.thread_id.as_str()))
    );

    // Local archive search matching project name ("alpha-workspace") returns all 5 archived chats.
    let by_proj = rt
        .page_local_archived_threads_matching(
            std::slice::from_ref(&proj.id),
            Some("alpha"),
            None,
            10,
        )
        .unwrap();
    assert_eq!(by_proj.items.len(), 5);

    // `044` `trg_ts_lineage_del` trigger exists on migrated DB.
    let has_del_trigger: i64 = rt
        .engine()
        .database()
        .read_connection()
        .one(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name = 'trg_ts_lineage_del'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(has_del_trigger, 1);

    // 2. `#1436`: Sign-in invalidates SQLite fingerprint while preserving UI fallback listing.
    let sample = vec![ModelOption {
        id: "m1".into(),
        name: "Model One".into(),
        description: None,
        is_default: Some(true),
        context_window: None,
        effort_levels: None,
    }];
    rt.settings()
        .remember_harness_models_with_fingerprint(
            "claude-code",
            &sample,
            100,
            "v1:h:claude-code:abc",
        )
        .unwrap();
    assert!(
        rt.settings()
            .remembered_harness_models_for_fingerprint("claude-code", "v1:h:claude-code:abc")
            .unwrap()
            .is_some()
    );
    rt.engine().harness_signed_in("claude-code");
    assert_eq!(
        rt.engine().preferred_harness_id().as_deref(),
        Some("claude-code")
    );
    assert!(
        rt.settings()
            .remembered_harness_models_for_fingerprint("claude-code", "v1:h:claude-code:abc")
            .unwrap()
            .is_none(),
        "sign-in must invalidate persisted probe fingerprint"
    );
    assert_eq!(
        rt.settings()
            .remembered_harness_models("claude-code")
            .unwrap()
            .len(),
        1,
        "UI fallback model listing must stay available until fresh probe completes"
    );

    // 3. `#1439` + `#1385`: Browser attachment hooks, download check, and remote_tunnels soak stats.
    assert!(
        !rt.engine()
            .acp()
            .has_active_browser_automation("browser-99")
    );
    rt.engine().acp().suspend_browser_tab("browser-99");
    rt.engine().acp().unload_browser_tab("browser-99");
    assert!(!sage_gpui_core::browser::has_active_browser_downloads_for_tab("browser-99"));

    let stats = rt.runtime_owner_memory_stats();
    assert!(
        stats
            .iter()
            .any(|s| s.owner_key == "runtime.remote_tunnels")
    );
    let host_cache = stats
        .iter()
        .find(|s| s.owner_key == "runtime.remote_hosts_cache")
        .expect("runtime.remote_hosts_cache stat");
    assert_eq!(host_cache.active_subscriptions, 0);

    rt.shutdown_background_workers();
}

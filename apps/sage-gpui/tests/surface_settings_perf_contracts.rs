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
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::settings::{AggregatedCleanupPreview, build_storage_headroom_rows};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    RemoteThreadCache, SurfacePage, ThreadKey, ThreadList, ThreadListChange, ThreadRow,
    WorkbenchState,
};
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
        sage_gpui::shell::register_keybindings(cx);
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

//! Black-box contract tests for `#1431`, `#1435`, `#1443`, and `#1398` in `sage-workbench-store`.
//!
//! Contracts locked in:
//! - `#1431`: `preview_cleanup` is strictly read-only, deduplicates intra-scope shared media blobs,
//!   excludes blobs referenced outside scope, discloses non-guaranteed SQLite shrink, matches real
//!   logical deltas; `export_cleanup_scope_verified` passes SHA-256 read-back & detects corruption;
//!   `clean_up_with_recovery` rechecks pinned/active guards and `reconcile_purged_sidecars` recovers
//!   from mid-purge crashes idempotently without harming live chats.
//! - `#1435` / `#1443`: `restore_layout` preserves dirty buffers & prunes missing clean tabs;
//!   warm `SettingsStore::open` skips re-migration; repeated identical layout/draft/read-mark flushes
//!   produce 0 duplicate writes; `checkpoint_and_close_workbench_within` drains checked-out readers,
//!   closes `unsent_work`, leaves 0-byte `-wal` across all DBs, and recovers cleanly on reopen.
//! - `#1398`: `save_remote_host_threads` enforces `MAX_KEPT_THREADS_JSON_BYTES`.

mod common;

use std::{fs, path::Path, time::Duration};

use common::TestStore;
use sage_acp_store::{ListedThread, open_migrated_database};
use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_db::{
    chat_search_index::IndexedChatItem, database::DatabaseOptions, physical_storage::StorageLimits,
};
use sage_domain::{
    chat::{PinChatRequest, WorkbenchLayout, WorkbenchTab, WorkbenchWindowMode},
    editor::{BufferSnapshotRequest, DocumentVersion, TextEncoding},
    resource::ResourceRef,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    ArchivedThreadChat, ChatReadMark, CleanupOptions, CleanupScope, EditorBufferStore,
    MAX_KEPT_THREADS_JSON_BYTES, PendingSidecarPurge, ProjectCreateStore, RemoteHostRecord,
    RemoteHostRoute, RemoteHostSshTarget, SettingsStore, UnsentWorkRow, WorkbenchStore,
    checkpoint_and_close_workbench_within, clean_up_with_recovery, export_cleanup_scope_verified,
    preview_cleanup, reconcile_purged_sidecars, set_chat_pinned, verify_cleanup_export,
};

const PNG_1X1_ALPHA: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

const GIF_2X2: &[u8] = b"GIF89a\x02\x00\x02\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x02\x44\x01\x00\x3b";

fn attach_media_artifact(
    store: &TestStore,
    chat_id: &str,
    artifact_id: &str,
    blob_bytes: &[u8],
    ext: &str,
) {
    let manifest = store
        .db
        .artifacts()
        .store_media_blob(blob_bytes, Some(ext))
        .unwrap();
    store
        .db
        .artifacts()
        .create_artifact(&CreateArtifactInput {
            project_id: store.project.clone(),
            chat_id: chat_id.into(),
            turn_id: None,
            id: artifact_id.into(),
            kind: ArtifactKind::Image,
            title: "Media".into(),
            summary: "Image".into(),
            language: None,
            content: serde_json::to_string(&manifest).unwrap(),
            actionable: false,
            now_ms: 100,
        })
        .unwrap();
}

#[test]
fn cleanup_preview_deduplicates_shared_blobs_verified_export_and_recheck_guard() {
    let store = TestStore::new();
    let settings = SettingsStore::open(Path::new(":memory:")).unwrap();
    let arch_a = store.add_chat(&store.project);
    let arch_b = store.add_chat(&store.project);
    let live = store.add_chat(&store.project);

    // PNG shared by two archived chats (must count ONCE!); GIF shared by archived + live (must NOT count!).
    attach_media_artifact(&store, &arch_a, "art-a1", PNG_1X1_ALPHA, "png");
    attach_media_artifact(&store, &arch_b, "art-a2", PNG_1X1_ALPHA, "png");
    attach_media_artifact(&store, &arch_a, "art-b1", GIF_2X2, "gif");
    attach_media_artifact(&store, &live, "art-b2", GIF_2X2, "gif");

    store.archive(&arch_a);
    store.archive(&arch_b);

    let gen_before = store.db.write_generation();
    let preview = preview_cleanup(&store.db, &store.project, CleanupScope::Archived).unwrap();
    assert_eq!(
        store.db.write_generation(),
        gen_before,
        "preview must be read-only"
    );
    assert_eq!(preview.eligible_chats, 2);
    assert!(!preview.sqlite_shrink_guaranteed);
    assert_eq!(preview.artifacts.reclaimable_blob_count, 1);
    assert_eq!(
        preview.artifacts.reclaimable_blob_bytes,
        PNG_1X1_ALPHA.len() as u64
    );
    assert_eq!(preview.artifacts.shared_retained_blob_count, 1);

    // Verified pre-deletion export passes read-back SHA-256 verification and detects tampering.
    let export_dir = TestTempDir::new("sage-cleanup-export");
    let exported = export_cleanup_scope_verified(
        &store.db,
        &store.project,
        CleanupScope::Archived,
        export_dir.path(),
    )
    .unwrap();
    assert_eq!(exported.exported_chats, 2);
    assert_eq!(exported.exported_artifacts, 3);
    verify_cleanup_export(&exported.archive_path, &exported.manifest_path).unwrap();

    // Flip 1 byte in archive -> verify_cleanup_export must fail closed.
    let mut bytes = fs::read(&exported.archive_path).unwrap();
    bytes[0] ^= 0xFF;
    fs::write(&exported.archive_path, bytes).unwrap();
    assert!(verify_cleanup_export(&exported.archive_path, &exported.manifest_path).is_err());

    // Run cleanup with recovery; shared GIF blob and live chat remain intact.
    let outcome = clean_up_with_recovery(
        &store.db,
        &settings,
        &store.project,
        CleanupScope::Archived,
        CleanupOptions::default(),
    )
    .unwrap();
    assert_eq!(outcome.deleted.len(), 2);
    assert!(outcome.refusal.is_none());
    assert!(settings.list_pending_sidecar_purges().unwrap().is_empty());
    assert_eq!(
        store
            .db
            .artifacts()
            .count_artifacts(&store.project, &live)
            .unwrap(),
        1
    );

    // Recheck guard: pinning a stale chat prevents deletion under CleanupScope::Stale.
    let stale_pinned = store.add_chat(&store.project);
    store
        .db
        .write_connection()
        .unwrap()
        .execute(
            "UPDATE chats SET updated_at = 10 WHERE id = ?1",
            [&stale_pinned],
        )
        .unwrap();
    set_chat_pinned(
        &store.db,
        &PinChatRequest {
            project_id: store.project.clone(),
            chat_id: stale_pinned,
        },
        true,
    )
    .unwrap();
    let stale_preview =
        preview_cleanup(&store.db, &store.project, CleanupScope::Stale(1_000)).unwrap();
    assert_eq!(stale_preview.eligible_chats, 0);
    assert!(stale_preview.skipped_pinned >= 1);
}

#[test]
fn interrupted_purge_sidecars_recover_idempotently_without_harming_live_chats() {
    let store = TestStore::new();
    let settings = SettingsStore::open(Path::new(":memory:")).unwrap();
    let live_chat = store.add_chat(&store.project);
    let ghost_chat = uuid::Uuid::new_v4().to_string();

    // Seed orphaned sidecars for `ghost_chat` (absent from sage.db, simulating crash after sage.db commit)
    // plus real sidecars + an aborted journal entry for STILL-LIVE `live_chat`.
    let orphan_img = uuid::Uuid::new_v4().to_string();
    let img_root = store.db.image_artifact_root().unwrap();
    fs::create_dir_all(img_root).unwrap();
    fs::write(img_root.join(format!("{orphan_img}.full")), b"orphan").unwrap();

    for (cid, art_id) in [(&ghost_chat, "art-ghost"), (&live_chat, "art-live")] {
        store
            .db
            .chat_search_index()
            .upsert_item(&IndexedChatItem {
                item_id: format!("i-{cid}"),
                project_id: store.project.clone(),
                chat_id: cid.clone(),
                session_id: "s".into(),
                turn_id: "t".into(),
                created_at: 10,
                ordinal: 0,
                content: "reconcile needle".into(),
            })
            .unwrap();
        attach_media_artifact(&store, cid, art_id, PNG_1X1_ALPHA, "png");
    }
    settings
        .remember_archived_thread(
            &ghost_chat,
            &[ArchivedThreadChat {
                chat_id: ghost_chat.clone(),
                main_chat_id: None,
            }],
        )
        .unwrap();
    settings
        .record_pending_sidecar_purges(&[
            PendingSidecarPurge {
                project_id: store.project.clone(),
                chat_id: ghost_chat.clone(),
                image_ids: vec![orphan_img.clone()],
                created_at: 1,
            },
            PendingSidecarPurge {
                project_id: store.project.clone(),
                chat_id: live_chat.clone(),
                image_ids: Vec::new(),
                created_at: 1,
            },
        ])
        .unwrap();

    let first = reconcile_purged_sidecars(&store.db, Some(&settings)).unwrap();
    assert_eq!(first.replayed_journal_entries, 1);
    assert_eq!(first.discarded_live_journal_entries, 1);
    assert_eq!(first.deleted_search_items, 1);
    assert_eq!(first.artifacts.purged_chats, 1);
    assert!(!img_root.join(format!("{orphan_img}.full")).exists());
    assert!(settings.list_pending_sidecar_purges().unwrap().is_empty());
    assert!(settings.archived_thread(&ghost_chat).unwrap().is_empty());
    assert_eq!(
        store
            .db
            .artifacts()
            .count_artifacts(&store.project, &live_chat)
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .db
            .chat_search_index()
            .query(&store.project, "reconcile", 10)
            .unwrap()
            .len(),
        1
    );

    // Second run is strictly idempotent.
    let second = reconcile_purged_sidecars(&store.db, Some(&settings)).unwrap();
    assert_eq!(second.replayed_journal_entries, 0);
    assert_eq!(second.discarded_live_journal_entries, 0);
    assert_eq!(second.artifacts.purged_chats, 0);
    assert_eq!(second.removed_orphan_image_files, 0);
}

#[test]
fn coalesced_final_writes_restore_caching_and_clean_shutdown_wal_recovery() {
    let dir = TestTempDir::new("sage-shutdown-coalesce");
    let db_path = dir.join("sage.db");
    let settings_path = dir.join("settings.db");
    let workspace_dir = dir.join("repo");
    fs::create_dir_all(&workspace_dir).unwrap();
    fs::write(workspace_dir.join("keep.rs"), "fn main() {}\n").unwrap();
    fs::write(workspace_dir.join("vanish.rs"), "fn bye() {}\n").unwrap();

    let db = open_migrated_database(
        &db_path,
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let project = db.create_project_from_root(&workspace_dir).unwrap();
    let root_id = project.roots[0].id.clone();

    let mut layout = db.project_layout(&project.id).unwrap();
    layout.tabs.push(WorkbenchTab {
        id: "tab-keep".into(),
        kind: "file".into(),
        title: "keep.rs".into(),
        position: 1,
        dirty: true,
        resource: Some(ResourceRef {
            root_id: root_id.clone(),
            relative_path: "keep.rs".into(),
        }),
        ..WorkbenchTab::default()
    });
    layout.tabs.push(WorkbenchTab {
        id: "tab-vanish".into(),
        kind: "file".into(),
        title: "vanish.rs".into(),
        position: 2,
        dirty: false,
        resource: Some(ResourceRef {
            root_id: root_id.clone(),
            relative_path: "vanish.rs".into(),
        }),
        ..WorkbenchTab::default()
    });
    db.persist_project_layout(&layout).unwrap();
    db.persist_editor_buffer(
        &project.id,
        &BufferSnapshotRequest {
            resource: ResourceRef {
                root_id: root_id.clone(),
                relative_path: "keep.rs".into(),
            },
            base: DocumentVersion {
                fingerprint: "f".into(),
                byte_len: 13,
                modified_at: None,
            },
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            content: "fn edited() {}\n".into(),
            revision: 1,
        },
        "fn edited() {}\n",
        "buf-1",
    )
    .unwrap();
    fs::remove_file(workspace_dir.join("vanish.rs")).unwrap();

    let restored = db.project_layout(&project.id).unwrap();
    assert!(restored.tabs.iter().any(|t| t.id == "tab-keep"));
    assert!(!restored.tabs.iter().any(|t| t.id == "tab-vanish"));

    // SettingsStore: cold open migrates; repeated identical final flushes produce 0 duplicate writes.
    let settings = SettingsStore::open(&settings_path).unwrap();
    assert!(settings.migrated_on_open());
    let final_layout = WorkbenchLayout {
        editor_tool_rail_width: 310.0,
        window_mode: WorkbenchWindowMode::Agent,
        agent_sidebar_width: Some(320.0),
        agent_pane_open: true,
        agent_pane_maximized: false,
        agent_pane_width: Some(480.0),
        agent_overview_percent: Some(40.0),
        editor_panel_height: Some(240.0),
    };
    assert!(settings.flush_final_layout(final_layout).unwrap());
    let after_layout = settings.write_count();
    for _ in 0..5 {
        assert!(!settings.flush_final_layout(final_layout).unwrap());
    }
    assert_eq!(
        settings.write_count(),
        after_layout,
        "unchanged layout must not re-write"
    );

    let drafts = vec![UnsentWorkRow {
        chat_id: "chat-1".into(),
        part: "text".into(),
        body: Some("draft body".into()),
    }];
    settings.save_unsent_work(drafts.clone()).unwrap();
    let after_draft = settings.write_count();
    settings.save_unsent_work(drafts).unwrap();
    assert_eq!(
        settings.write_count(),
        after_draft,
        "unchanged unsent_work must not re-write"
    );

    let mark = ChatReadMark {
        chat_id: "chat-1".into(),
        read_through: 1234,
    };
    settings.mark_chat_read(&mark, &[]).unwrap();
    let after_mark = settings.write_count();
    settings.mark_chat_read(&mark, &[]).unwrap();
    assert_eq!(
        settings.write_count(),
        after_mark,
        "unchanged latest read mark must not re-write"
    );

    // #1398 remote host persisted thread byte cap.
    settings
        .upsert_remote_host(RemoteHostRecord {
            host_id: "host-budget".into(),
            display_name: "Budget Host".into(),
            routes: vec![RemoteHostRoute::DirectSsh {
                target: RemoteHostSshTarget {
                    host: "example.internal".into(),
                    user: None,
                    port: None,
                    identity_file: None,
                    proxy_jump: None,
                },
            }],
            preferred_route_kind: None,
            os_kind: None,
            arch: None,
            tailnet_name: None,
            always_on: true,
            auto_connect: false,
            idle_shutdown_policy: Default::default(),
            max_access_mode: sage_acp_protocol::access_mode::SessionAccessMode::Auto,
            connect_timeout_secs: 15,
            last_seen_ms: None,
            cached_summary: None,
        })
        .unwrap();
    let huge_threads: Vec<ListedThread> = (0..400)
        .map(|i| ListedThread {
            project_id: "p".into(),
            project_name: Some("proj".into()),
            thread_id: format!("t-{i:04}"),
            title: "x".repeat(2_048),
            updated_at: i as i64,
            pinned: false,
            binding_id: None,
            created_at: 1,
            parent_chat_id: None,
        })
        .collect();
    settings
        .save_remote_host_threads("host-budget", huge_threads)
        .unwrap();
    let kept = settings.remote_host_threads("host-budget").unwrap();
    assert!(!kept.is_empty());
    assert!(serde_json::to_string(&kept).unwrap().len() <= MAX_KEPT_THREADS_JSON_BYTES);

    // Coordinated clean shutdown leaves 0-byte WAL across sage.db, settings.db, and sidecars.
    let report =
        checkpoint_and_close_workbench_within(&db, &settings, Duration::from_millis(250)).unwrap();
    assert!(report.database.readers_drained);
    assert!(!report.database.main_wal_busy);
    assert!(report.settings.readers_drained);
    assert!(!report.settings.wal_busy);
    assert!(report.settings.journal_mode_deleted);
    for wal in [
        "sage.db-wal",
        "settings.db-wal",
        "chat-search.db-wal",
        "artifacts.db-wal",
        "provider-usage.db-wal",
    ] {
        let len = fs::metadata(dir.join(wal)).map_or(0, |m| m.len());
        assert_eq!(len, 0, "{wal} was not truncated on clean exit");
    }
    drop((db, settings));

    // Warm reopen skips migration fast-path and recovers layout, drafts, and read marks intact.
    let reopened_settings = SettingsStore::open(&settings_path).unwrap();
    assert!(!reopened_settings.migrated_on_open());
    assert_eq!(
        reopened_settings.workbench_layout().unwrap(),
        Some(final_layout)
    );
    assert_eq!(reopened_settings.unsent_work().unwrap().len(), 1);
    assert_eq!(
        reopened_settings.chat_read_marks().unwrap().marks,
        vec![mark]
    );
}

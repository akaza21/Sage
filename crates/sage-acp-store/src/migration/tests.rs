use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

#[cfg(windows)]
use super::manifest::{ReplacementManifest, write_stage};
use super::{delegation_delivery::VERSION as CURRENT_SCHEMA_VERSION, *};
use crate::{project_migration, store::load_chat_page};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};

struct TestDir(
    sage_test_support::temp_dir::TestTempDir,
    #[expect(
        dead_code,
        reason = "held so the override lasts as long as the directory"
    )]
    test_failpoint::AvailableBytesGuard,
);

impl TestDir {
    fn new() -> Self {
        let available_bytes = test_failpoint::override_available_bytes(u64::MAX);
        Self(
            sage_test_support::temp_dir::TestTempDir::new("sage-migration-test"),
            available_bytes,
        )
    }

    fn database(&self) -> PathBuf {
        self.0.join("sage.db")
    }

    fn paths(&self) -> MigrationPaths {
        MigrationPaths::new(&self.database()).unwrap()
    }

    fn at_version(version: u32) -> Self {
        let directory = Self::new();
        create_at_version(&directory.database(), version);
        directory
    }
}

type Step = fn(&mut Connection) -> AppResult<()>;

const STEPS_FROM_V5: [Step; 38] = [
    schema_upgrade::apply_v5,
    schema_upgrade::apply_v6,
    schema_upgrade::apply_v7,
    schema_upgrade::apply_v8,
    schema_upgrade::apply_v9,
    schema_upgrade::apply_v10,
    schema_upgrade::apply_v11,
    schema_upgrade::apply_v12,
    schema_upgrade::apply_v13,
    schema_upgrade::apply_v14,
    schema_upgrade::child_thread::apply_v15,
    schema_upgrade::child_thread::apply_v16,
    schema_upgrade::item_kind::apply_v17,
    schema_upgrade::item_kind::apply_v18,
    workspace_changes::apply,
    title_provenance::apply,
    session_scope::apply,
    notifications::apply,
    config_choices::apply,
    session_resume_link::apply,
    title_source::apply,
    session_facts_turn_index::apply,
    operation_terminal_index::apply,
    turn_undo_intent_indexes::apply,
    imported_history::apply,
    session_capabilities::apply,
    child_thread_states::apply,
    private_projects::apply,
    sign_in_evidence_indexes::apply,
    agent_file_writes::apply,
    catalog_capabilities::apply,
    turn_usage_limit_reset::apply,
    delegation_and_limits::apply,
    item_updated_index::apply,
    turn_app_closed_reason::apply,
    chat_project_move_guard::apply,
    fork_rebind_identity_guard::apply,
    delegation_delivery::apply,
];

fn create_at_version(path: &Path, version: u32) {
    let mut connection = Connection::open(path).unwrap();
    for sql in [INITIAL, V2, V3] {
        connection.execute_batch(sql).unwrap();
    }
    project_migration::migrate(&mut connection).unwrap();
    let root = path.parent().unwrap().join("root");
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    connection
        .execute_batch(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at)
             VALUES ('project-a','Project',1,1,1);
             INSERT INTO workbench_tabs(id,project_id,kind,title,position,pinned,dirty,status,metadata_json,created_at,updated_at)
             VALUES ('chat-a','project-a','chat','Chat',0,0,0,NULL,'{}',1,1);
             INSERT INTO agent_sessions(id,project_id,chat_tab_id,harness_id,status,last_committed_sequence,created_at,updated_at)
             VALUES ('session-a','project-a','chat-a','simulator','complete',1,1,2);
             INSERT INTO session_events(id,session_id,sequence,kind,payload_json,created_at)
             VALUES ('event-1','session-a',1,'message','{\"role\":\"assistant\",\"text\":\"hello\"}',2);",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_roots(id,project_id,absolute_path,canonical_key,ordinal)
             VALUES ('root-a','project-a',?1,?2,0)",
            params![
                root.to_string_lossy(),
                sage_project::conservative_overlap_key(&root)
            ],
        )
        .unwrap();
    for step in &STEPS_FROM_V5[..version as usize - 4] {
        step(&mut connection).unwrap();
    }
    connection.close().unwrap();
}

fn user_rows(connection: &Connection) -> String {
    connection
        .query_row(
            "SELECT json_array(p.name,r.absolute_path,t.kind,t.title,c.title,a.tab_id,i.id,i.kind,i.lifecycle,i.payload_json)
             FROM projects p JOIN project_roots r ON r.project_id=p.id
             JOIN workbench_tabs t ON t.project_id=p.id JOIN chats c ON c.project_id=p.id
             JOIN chat_tabs a ON a.chat_id=c.id JOIN items i ON i.chat_id=c.id",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn assert_current(connection: &Connection, case: &str) {
    assert_eq!(
        fingerprint::classify_connection(connection).unwrap(),
        fingerprint::CURRENT_SCHEMA_CLASS,
        "{case}"
    );
}

fn backup_paths(paths: &MigrationPaths, version: u32) -> MigrationPaths {
    if version >= 16 {
        v18_backup::paths_for_v18(paths)
    } else {
        paths.clone()
    }
}

/// Unix cannot create the backup, so there the upgrade starts from a retained pair.
fn seed_backup_where_creation_is_unavailable(paths: &MigrationPaths) {
    #[cfg(windows)]
    let _ = paths;
    #[cfg(not(windows))]
    {
        let source = open_read_only(&paths.live).unwrap();
        let source_set = backup::source_set(paths, &source).unwrap();
        let database = database_fingerprint(&source).unwrap();
        fs::copy(&paths.live, &paths.backup_final).unwrap();
        let backup = file_fingerprint(&paths.backup_final).unwrap();
        let manifest = manifest::BackupManifest::new(source_set, backup, database, 1);
        manifest::write_stage(&paths.manifest_final, &manifest).unwrap();
    }
}

#[test]
fn every_schema_upgrades_with_its_rows_and_a_verified_backup() {
    for version in (5..=18).chain([CURRENT_SCHEMA_VERSION - 1]) {
        let case = format!("source v{version}");
        let directory = TestDir::at_version(version);
        let rows = user_rows(&open_read_only(&directory.database()).unwrap());
        let backup = backup_paths(&directory.paths(), version);
        if version < 18 {
            seed_backup_where_creation_is_unavailable(&backup);
        }
        let upgraded = open_or_migrate(&directory.database()).expect(&case);
        assert_current(&upgraded, &case);
        assert_eq!(user_rows(&upgraded), rows, "{case}");
        if version < 18 {
            backup::verify_retained_pair(&backup).expect(&case);
            let original = open_read_only(&backup.backup_final).unwrap();
            assert_eq!(
                fingerprint::classify_connection(&original).ok(),
                SchemaClass::at_version(version)
            );
            assert_eq!(user_rows(&original), rows, "{case}");
        }
    }
}

#[test]
fn a_failed_upgrade_rolls_back_and_the_retry_succeeds() {
    for (version, failpoint) in [
        (5, "v5-to-v7-after-v6"),
        (8, "v8-to-v9-after-schema"),
        (13, "v13-to-v14-after-schema"),
        (14, "v14-to-v15-after-schema"),
        (16, "v17-to-v18-after-markers"),
        (17, "v17-to-v18-after-schema"),
    ] {
        let directory = TestDir::at_version(version);
        let path = directory.database();
        let backup = backup_paths(&directory.paths(), version);
        seed_backup_where_creation_is_unavailable(&backup);
        let rows = user_rows(&open_read_only(&path).unwrap());
        test_failpoint::arm(failpoint);
        assert!(open_or_migrate(&path).is_err(), "{failpoint}");
        let source = open_read_only(&path).unwrap();
        assert_eq!(
            fingerprint::classify_connection(&source).ok(),
            SchemaClass::at_version(version),
            "{failpoint}"
        );
        assert_eq!(user_rows(&source), rows, "{failpoint}");
        drop(source);
        let backup_before = fs::read(&backup.backup_final).unwrap();
        let upgraded = open_or_migrate(&path).expect(failpoint);
        assert_current(&upgraded, failpoint);
        assert_eq!(user_rows(&upgraded), rows, "{failpoint}");
        assert_eq!(
            fs::read(&backup.backup_final).unwrap(),
            backup_before,
            "{failpoint}"
        );
    }
}

fn add_live_session(connection: &Connection) {
    let digest = "a".repeat(64);
    connection
        .execute_batch(&format!(
            "INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
             VALUES('live','project-a',1,'Live',1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at)
             VALUES('live','project-a','live',0,'binding','{digest}','external','{capabilities}','active','hot',1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
             VALUES('project-a','live','live',1,'running','{digest}',1);",
            capabilities = crate::store::test_fixtures::capabilities(),
        ))
        .unwrap();
}

fn add_live_turn(connection: &Connection, id: &str, ordinal: i64, state: &str) {
    connection
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
             VALUES(?1,'project-a','live','live',1,?2,?1,?3,'correlated',1,1,iif(?3='failed',2,NULL))",
            params![id, ordinal, state],
        )
        .unwrap();
}

#[test]
fn v10_usage_items_backfill_into_turn_usage_snapshots() {
    let directory = TestDir::at_version(10);
    let connection = Connection::open(directory.database()).unwrap();
    add_live_session(&connection);
    add_live_turn(&connection, "turn", 0, "running");
    let payload =
        r#"{"kind":"usage","payload":{"inputTokens":10,"outputTokens":4,"contextWindow":272000}}"#;
    let bytes = payload.len() as i64;
    let digest = format!("{:x}", Sha256::digest(payload.as_bytes()));
    connection
        .execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
             VALUES('usage','project-a','live','live','turn',1,0,'primary','usage','completed','usage',?1,?2,?3,1,1,1)",
            params![payload, bytes, digest],
        )
        .unwrap();
    connection
        .execute_batch(&format!(
            "UPDATE acp_session_usage SET item_count=item_count+1,item_bytes=item_bytes+{bytes},payload_bytes=payload_bytes+{bytes} WHERE session_id='live';
             UPDATE acp_project_usage SET item_count=item_count+1,payload_bytes=payload_bytes+{bytes};
             UPDATE acp_store_usage SET item_count=item_count+1,item_bytes=item_bytes+{bytes},shared_payload_bytes=shared_payload_bytes+{bytes};"
        ))
        .unwrap();
    connection.close().unwrap();
    seed_backup_where_creation_is_unavailable(&directory.paths());
    let migrated = open_or_migrate(&directory.database()).unwrap();
    let page = load_chat_page(
        &migrated,
        SageProjectId::parse("project-a").unwrap(),
        SageChatId::parse("live").unwrap(),
        None,
    )
    .unwrap();
    let turn = &page.turns.as_slice()[0];
    assert!(turn.items.as_slice().is_empty());
    let usage = turn.usage.as_ref().unwrap();
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.context_window
        ),
        (10, 4, Some(272_000))
    );
}

#[test]
fn only_empty_legacy_session_events_are_dropped_from_v10() {
    for with_event in [false, true] {
        let directory = TestDir::at_version(10);
        let connection = Connection::open(directory.database()).unwrap();
        connection
            .execute_batch(fingerprint::V10_LEGACY_SESSION_EVENTS)
            .unwrap();
        if with_event {
            connection
                .execute(
                    "INSERT INTO session_events(id,session_id,sequence,kind,payload_json,created_at)
                     SELECT 'event',id,0,'message','{}',1 FROM agent_sessions",
                    [],
                )
                .unwrap();
        }
        connection.close().unwrap();
        seed_backup_where_creation_is_unavailable(&directory.paths());
        let result = open_or_migrate(&directory.database());
        assert_eq!(result.is_err(), with_event);
        if let Ok(migrated) = result {
            assert_current(&migrated, "empty legacy events");
        }
    }
}

#[test]
fn later_upgrades_rewrite_the_stored_rows_they_retype() {
    let directory = TestDir::at_version(38);
    let connection = Connection::open(directory.database()).unwrap();
    add_live_session(&connection);
    for (ordinal, kind, message) in [
        (
            0,
            "other",
            "Turn was stopped by Sage before this turn finished.",
        ),
        (1, "other", "Sage closed before this turn finished."),
        (2, "other", "Harness process was terminated by Sage."),
        (3, "authRequired", "Please sign in again."),
    ] {
        let turn = format!("turn-{ordinal}");
        add_live_turn(&connection, &turn, ordinal, "failed");
        connection
            .execute(
                "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,created_at)
                 VALUES('project-a','live','live',?1,1,?2,?3,1)",
                params![turn, kind, message],
            )
            .unwrap();
    }
    connection
        .execute_batch(
            "INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
             VALUES('child-active','project-a',2,'Active',1,2),('child-done','project-a',3,'Done',1,3);
             INSERT INTO delegated_subthreads(child_chat_id,project_id,parent_chat_id,root_chat_id,depth,role,access_mode,workspace_mode,lifecycle,created_at,updated_at)
             VALUES('child-active','project-a','chat-a','chat-a',1,'review','readOnly','readOnly','active',10,20),
                   ('child-done','project-a','chat-a','chat-a',1,'research','readOnly','readOnly','completed',11,30);",
        )
        .unwrap();
    connection.close().unwrap();

    let upgraded = open_or_migrate(&directory.database()).unwrap();
    let rows = |sql: &str| -> String { upgraded.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        rows(
            "SELECT group_concat(kind) FROM (SELECT kind FROM acp_turn_terminal_reasons ORDER BY turn_id)"
        ),
        "appClosed,appClosed,other,authRequired"
    );
    assert_eq!(
        rows(
            "SELECT json_group_array(json_array(lifecycle,wake_mode,settle_generation,last_progress_at)) FROM delegated_subthreads ORDER BY child_chat_id"
        ),
        r#"[["running","always",0,20],["completed","always",0,30]]"#
    );
}

#[test]
fn a_new_database_reopens_without_a_retained_backup() {
    let directory = TestDir::new();
    for _ in 0..2 {
        let opened = open_or_migrate(&directory.database()).unwrap();
        assert_current(&opened, "new database");
        drop(opened);
        assert!(!directory.paths().has_backup_artifact());
    }
}

#[test]
fn a_schema_that_does_not_match_its_version_is_rejected_unchanged() {
    for (schema, claimed) in [
        (4, 5),
        (6, 7),
        (18, 17),
        (CURRENT_SCHEMA_VERSION, CURRENT_SCHEMA_VERSION + 1),
    ] {
        let directory = TestDir::at_version(schema);
        let path = directory.database();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(&format!(
                "INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES({claimed},0);
                 DELETE FROM schema_migrations WHERE version>{claimed};
                 PRAGMA user_version={claimed};"
            ))
            .unwrap();
        connection.close().unwrap();
        let before = file_fingerprint(&path).unwrap();
        assert!(
            open_or_migrate(&path).is_err(),
            "v{schema} claiming v{claimed}"
        );
        assert_eq!(before, file_fingerprint(&path).unwrap());
    }
}

fn live_files(paths: &MigrationPaths) -> [fingerprint::FileFingerprint; 3] {
    [&paths.live, &paths.live_wal, &paths.live_shm].map(|path| file_fingerprint(path).unwrap())
}

fn write_in_wal(path: &Path, sql: &str) -> Connection {
    let writer = Connection::open(path).unwrap();
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    writer.execute_batch(sql).unwrap();
    writer
}

const RENAME_PROJECT: &str = "UPDATE projects SET name='committed-in-wal'";

#[test]
fn the_probe_reads_committed_wal_frames_without_touching_the_source() {
    for (sql, expected) in [
        (RENAME_PROJECT, Some(SchemaClass::LegacyV4)),
        ("CREATE TABLE injected(value TEXT)", None),
    ] {
        let directory = TestDir::at_version(4);
        let _writer = write_in_wal(&directory.database(), sql);
        let paths = directory.paths();
        let before = live_files(&paths);
        assert_eq!(probe::classify_live(&paths).ok(), expected, "{sql}");
        assert_eq!(before, live_files(&paths), "{sql}");
    }
}

#[test]
fn a_probe_interrupted_at_any_point_starts_over() {
    for prefix in ["manifest", "partial-main", "partial-wal", "complete"] {
        let directory = TestDir::at_version(4);
        let _writer = write_in_wal(&directory.database(), RENAME_PROJECT);
        let paths = directory.paths();
        probe::write_current_identity(&paths).unwrap();
        let main = fs::read(&paths.live).unwrap();
        let wal = fs::read(&paths.live_wal).unwrap();
        match prefix {
            "partial-main" => fs::write(&paths.probe_main, &main[..main.len() / 2]).unwrap(),
            "partial-wal" => {
                fs::write(&paths.probe_main, &main).unwrap();
                fs::write(&paths.probe_wal, &wal[..wal.len() / 2]).unwrap();
            }
            "complete" => {
                fs::write(&paths.probe_main, &main).unwrap();
                fs::write(&paths.probe_wal, &wal).unwrap();
                fs::write(&paths.probe_shm, vec![0_u8; 32_768]).unwrap();
            }
            _ => {}
        }
        assert_eq!(
            probe::classify_live(&paths).ok(),
            Some(SchemaClass::LegacyV4),
            "{prefix}"
        );
        for artifact in [
            &paths.probe_main,
            &paths.probe_wal,
            &paths.probe_shm,
            &paths.probe_manifest,
        ] {
            assert!(!artifact.exists(), "{prefix}: {}", artifact.display());
        }
    }
}

#[test]
fn foreign_probe_files_block_and_are_preserved() {
    for orphan in [true, false] {
        let directory = TestDir::at_version(4);
        let _writer = write_in_wal(&directory.database(), RENAME_PROJECT);
        let paths = directory.paths();
        let artifact = if orphan {
            fs::write(&paths.probe_main, "foreign").unwrap();
            &paths.probe_main
        } else {
            probe::write_current_identity(&paths).unwrap();
            let manifest = fs::read_to_string(&paths.probe_manifest).unwrap();
            fs::write(
                &paths.probe_manifest,
                manifest.replace("sage-ade", "foreign"),
            )
            .unwrap();
            &paths.probe_manifest
        };
        let source = live_files(&paths);
        let before = fs::read(artifact).unwrap();
        assert!(open_or_migrate(&paths.live).is_err(), "orphan {orphan}");
        assert_eq!(before, fs::read(artifact).unwrap(), "orphan {orphan}");
        assert_eq!(source, live_files(&paths), "orphan {orphan}");
    }
}

#[test]
fn a_probe_copy_that_differs_from_the_source_is_rejected() {
    let directory = TestDir::at_version(4);
    let _writer = write_in_wal(&directory.database(), RENAME_PROJECT);
    let paths = directory.paths();
    let [main, wal, shm] = live_files(&paths);
    fs::copy(&paths.live, &paths.probe_main).unwrap();
    fs::write(&paths.probe_wal, "not-the-source-wal").unwrap();
    assert!(probe::verify_snapshot(&paths, &main, &wal, &shm).is_err());
}

#[test]
fn a_source_that_cannot_be_backed_up_is_left_alone() {
    for case in ["busy", "oversized-title", "full-disk", "read-only"] {
        let directory = TestDir::at_version(4);
        let paths = directory.paths();
        let source = Connection::open(&paths.live).unwrap();
        let mut full_disk = None;
        match case {
            "busy" => source.execute_batch("BEGIN IMMEDIATE").unwrap(),
            "oversized-title" => {
                source
                    .execute("UPDATE workbench_tabs SET title=?1", ["x".repeat(1025)])
                    .unwrap();
            }
            "full-disk" => {
                full_disk = Some(test_failpoint::override_available_bytes(
                    limits::MIGRATION_FREE_BYTES - 1,
                ));
            }
            _ if cfg!(windows) => set_read_only(&paths.live, true),
            _ => continue,
        }
        let result = open_or_migrate(&paths.live);
        drop(full_disk);
        if case == "read-only" {
            set_read_only(&paths.live, false);
        }
        assert!(result.is_err(), "{case}");
        assert!(!paths.has_backup_artifact(), "{case}");
        assert_eq!(
            classify_path(&paths.live).unwrap(),
            SchemaClass::LegacyV4,
            "{case}"
        );
    }
}

fn set_read_only(path: &Path, read_only: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(read_only);
    fs::set_permissions(path, permissions).unwrap();
}

#[test]
fn legacy_row_limits_accept_the_exact_count_and_reject_one_more() {
    let directory = TestDir::at_version(4);
    let connection = Connection::open(directory.database()).unwrap();
    connection
        .execute(
            "INSERT INTO editor_buffers(project_id,root_id,relative_path,base_fingerprint,base_byte_len,base_modified_at,line_ending,buffer_content,buffer_byte_len,buffer_fingerprint,revision,pending_temp_path,updated_at)
             VALUES ('project-a','root-a','one.txt',?1,0,NULL,'none','',0,?1,1,NULL,1)",
            ["a".repeat(64)],
        )
        .unwrap();
    let preflight =
        |bounds| limits::preflight_with_bounds(&connection, &directory.database(), bounds);
    let totals = preflight(limits::PRODUCTION_BOUNDS).unwrap();
    type SetBound = fn(&mut limits::PreflightBounds, i64);
    let bounds: [(&str, i64, SetBound); 11] = [
        ("projects", 1, |bounds, limit| bounds.projects = limit),
        ("roots", 1, |bounds, limit| bounds.roots = limit),
        ("roots per project", 1, |bounds, limit| {
            bounds.roots_per_project = limit
        }),
        ("tabs", 1, |bounds, limit| bounds.tabs = limit),
        ("tabs per project", 1, |bounds, limit| {
            bounds.tabs_per_project = limit
        }),
        ("buffers", 1, |bounds, limit| bounds.buffers = limit),
        ("buffers per project", 1, |bounds, limit| {
            bounds.buffers_per_project = limit
        }),
        ("events", 1, |bounds, limit| bounds.events = limit),
        ("events per session", 1, |bounds, limit| {
            bounds.events_per_session = limit
        }),
        (
            "metadata",
            totals.session_metadata_bytes,
            |bounds, limit| bounds.session_metadata_bytes = limit,
        ),
        ("payload", totals.payload_bytes, |bounds, limit| {
            bounds.payload_bytes = limit
        }),
    ];
    for (name, exact, set) in bounds {
        for (limit, accepted) in [(exact, true), (exact - 1, false)] {
            let mut bounds = limits::PRODUCTION_BOUNDS;
            set(&mut bounds, limit);
            assert_eq!(preflight(bounds).is_ok(), accepted, "{name} <= {limit}");
        }
    }
}

#[cfg(unix)]
#[test]
fn unix_refuses_to_create_a_backup_and_preserves_the_source() {
    for version in [4, 13, 16] {
        let directory = TestDir::at_version(version);
        let paths = directory.paths();
        let before = file_fingerprint(&paths.live).unwrap();
        for _ in 0..2 {
            let Err(AppError::InvalidRequest(message)) = open_or_migrate(&paths.live) else {
                panic!("v{version} was upgraded without a backup")
            };
            assert!(message.contains("not admitted on this platform"));
            assert_eq!(file_fingerprint(&paths.live).unwrap(), before);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_database_is_rejected() {
    let directory = TestDir::new();
    let target = directory.0.join("outside.db");
    create_at_version(&target, CURRENT_SCHEMA_VERSION);
    let before = fs::read(&target).unwrap();
    std::os::unix::fs::symlink(&target, directory.database()).unwrap();
    assert!(open_or_migrate(&directory.database()).is_err());
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[cfg(windows)]
fn ensure_backup(paths: &MigrationPaths) {
    let _lock = MigrationLock::acquire(paths.parent()).unwrap();
    ensure(paths).unwrap();
}

#[cfg(windows)]
#[test]
fn v1_to_v4_sources_are_replaced_and_keep_a_verified_backup() {
    for version in 1..=3 {
        let directory = TestDir::new();
        let connection = Connection::open(directory.database()).unwrap();
        for sql in &[INITIAL, V2, V3][..version] {
            connection.execute_batch(sql).unwrap();
        }
        if version == 2 {
            connection.pragma_update(None, "user_version", 2).unwrap();
        }
        connection.close().unwrap();
        let migrated = open_or_migrate(&directory.database()).unwrap();
        assert_current(&migrated, &format!("source v{version}"));
    }
    let directory = TestDir::at_version(4);
    let paths = directory.paths();
    let migrated = open_or_migrate(&paths.live).unwrap();
    assert_current(&migrated, "source v4");
    assert!(user_rows(&migrated).contains("hello"));
    drop(migrated);
    assert!(!paths.has_replacement_artifact());
    backup::verify_retained_pair(&paths).unwrap();
    append(&paths.backup_final, b"tampered");
    let live = file_fingerprint(&paths.live).unwrap();
    assert!(open_or_migrate(&paths.live).is_err());
    assert_eq!(live, file_fingerprint(&paths.live).unwrap());
}

#[cfg(windows)]
fn append(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

#[cfg(windows)]
#[test]
fn a_retry_after_a_checkpoint_reuses_the_backup_with_its_wal_rows() {
    for (version, failpoint) in [(4, "replacement-build"), (5, "v5-to-v7-after-v6")] {
        let directory = TestDir::at_version(version);
        let paths = directory.paths();
        let writer = write_in_wal(&paths.live, RENAME_PROJECT);
        test_failpoint::arm(failpoint);
        assert!(open_or_migrate(&paths.live).is_err(), "{failpoint}");
        backup::verify_retained_pair(&paths).unwrap();
        let backup_before = fs::read(&paths.backup_final).unwrap();
        writer
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
        writer.close().unwrap();

        let migrated = open_or_migrate(&paths.live).expect(failpoint);
        assert_current(&migrated, failpoint);
        assert!(user_rows(&migrated).contains("committed-in-wal"));
        assert_eq!(backup_before, fs::read(&paths.backup_final).unwrap());
        let original = open_read_only(&paths.backup_final).unwrap();
        let name: String = original
            .query_row("SELECT name FROM projects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(name, "committed-in-wal");
    }
}

#[cfg(windows)]
#[test]
fn an_upgrade_without_its_own_backup_is_rejected_unchanged() {
    for case in [
        "missing-manifest",
        "missing-backup",
        "tampered-manifest",
        "tampered-backup",
        "backup-of-another-database",
        "changed-since-the-backup",
    ] {
        let directory = TestDir::at_version(5);
        let paths = directory.paths();
        ensure_backup(&paths);
        match case {
            "missing-manifest" => fs::remove_file(&paths.manifest_final).unwrap(),
            "missing-backup" => fs::remove_file(&paths.backup_final).unwrap(),
            "tampered-manifest" => {
                let text = fs::read_to_string(&paths.manifest_final).unwrap();
                let mut manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
                manifest["source"]["database"]["logicalSha256"] = "0".repeat(64).into();
                fs::write(&paths.manifest_final, manifest.to_string()).unwrap();
            }
            "tampered-backup" => append(&paths.backup_final, b"tampered"),
            _ => {
                let mut live = Connection::open(&paths.live).unwrap();
                if case == "changed-since-the-backup" {
                    schema_upgrade::apply_v6(&mut live).unwrap();
                }
                live.execute_batch("UPDATE projects SET name='other'")
                    .unwrap();
            }
        }
        let files = || {
            [&paths.live, &paths.backup_final, &paths.manifest_final]
                .map(|path| fs::read(path).ok())
        };
        let before = files();
        assert!(open_or_migrate(&paths.live).is_err(), "{case}");
        assert!(files() == before, "{case}");
    }
}

#[cfg(windows)]
#[test]
fn a_crash_while_building_the_replacement_converges() {
    for prefix in [
        "backup-stage",
        "intent",
        "partial-stage",
        "complete-stage",
        "checkpointed",
        "both-manifests",
    ] {
        let directory = TestDir::at_version(4);
        let paths = directory.paths();
        {
            let _lock = MigrationLock::acquire(paths.parent()).unwrap();
            if prefix == "backup-stage" {
                let source = Connection::open(&paths.live).unwrap();
                let source_set = backup::source_set(&paths, &source).unwrap();
                let intent = backup::begin_backup_build(&paths, &source_set).unwrap();
                stage_owner::create_bound_stage(
                    &paths.backup_stage,
                    &paths.backup_journal,
                    &paths.backup_stage_owner,
                    &intent.nonce,
                )
                .unwrap();
                fs::write(&paths.backup_stage, b"partial-backup").unwrap();
            } else {
                let backup = ensure(&paths).unwrap();
                build_intent::begin(&paths, &backup).unwrap();
                match prefix {
                    "partial-stage" => {
                        create_replacement_stage(&paths);
                        fs::write(&paths.replacement_stage, b"partial-stage").unwrap();
                        fs::write(&paths.replacement_journal, b"partial-journal").unwrap();
                    }
                    "complete-stage" => build_replacement_stage(&paths, &backup),
                    "checkpointed" => {
                        build_replacement_stage(&paths, &backup);
                        checkpoint_source(&paths, &backup).unwrap();
                    }
                    "both-manifests" => {
                        build_replacement_stage(&paths, &backup);
                        write_replacement_manifest(&paths, backup);
                    }
                    _ => {}
                }
            }
        }
        let migrated = open_or_migrate(&paths.live).expect(prefix);
        assert_current(&migrated, prefix);
        assert!(user_rows(&migrated).contains("hello"), "{prefix}");
        assert!(!paths.has_replacement_artifact(), "{prefix}");
        backup::verify_retained_pair(&paths).expect(prefix);
    }
}

#[cfg(windows)]
#[test]
fn foreign_replacement_files_block_and_are_preserved() {
    for case in [
        "unowned-stage",
        "empty-stage",
        "stage-without-intent",
        "replaced-stage",
        "replaced-journal",
        "foreign-intent",
        "intent-of-another-source",
    ] {
        let directory = TestDir::at_version(4);
        let paths = directory.paths();
        let stage = &paths.replacement_stage;
        let intent = &paths.replacement_build_intent;
        let (artifact, contents) = if case == "stage-without-intent" {
            let foreign = TestDir::at_version(CURRENT_SCHEMA_VERSION);
            (stage, fs::read(foreign.database()).unwrap())
        } else {
            let _lock = MigrationLock::acquire(paths.parent()).unwrap();
            build_intent::begin(&paths, &ensure(&paths).unwrap()).unwrap();
            let text = fs::read_to_string(intent).unwrap();
            match case {
                "replaced-stage" | "replaced-journal" => {
                    create_replacement_stage(&paths);
                    if case == "replaced-stage" {
                        (stage, b"foreign".to_vec())
                    } else {
                        (&paths.replacement_journal, b"foreign".to_vec())
                    }
                }
                "foreign-intent" => (intent, text.replace("sage-ade", "foreign").into_bytes()),
                "intent-of-another-source" => {
                    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
                    value["sourceDatabase"]["logicalSha256"] = "0".repeat(64).into();
                    (intent, format!("{value}\n").into_bytes())
                }
                "empty-stage" => (stage, Vec::new()),
                _ => (stage, b"foreign".to_vec()),
            }
        };
        let foreign = directory.0.join("foreign");
        fs::write(&foreign, &contents).unwrap();
        fs::rename(&foreign, artifact).unwrap();
        let live = file_fingerprint(&paths.live).unwrap();
        assert!(open_or_migrate(&paths.live).is_err(), "{case}");
        assert_eq!(fs::read(artifact).unwrap(), contents, "{case}");
        assert_eq!(live, file_fingerprint(&paths.live).unwrap(), "{case}");
    }
}

#[cfg(windows)]
#[test]
fn a_crash_while_publishing_the_replacement_converges() {
    for phase in ["retire", "restore", "cleanup"] {
        for moved in 0..=3 {
            let directory = TestDir::at_version(4);
            let paths = directory.paths();
            {
                let _lock = MigrationLock::acquire(paths.parent()).unwrap();
                let backup = ensure(&paths).unwrap();
                build_intent::begin(&paths, &backup).unwrap();
                build_replacement_stage(&paths, &backup);
                write_replacement_manifest(&paths, backup);
                build_intent::finalize_published_manifest(&paths).unwrap();
            }
            let wal = (&paths.live_wal, &paths.retired_wal);
            let shm = (&paths.live_shm, &paths.retired_shm);
            let main = (&paths.live, &paths.retired_live);
            let retired = if phase == "retire" { moved } else { 3 };
            for (live, retired) in [wal, shm, main].into_iter().take(retired) {
                rename_if_present(live, retired);
            }
            if phase == "restore" {
                fs::remove_file(&paths.replacement_stage).unwrap();
                for (live, retired) in [shm, wal, main].into_iter().take(moved) {
                    rename_if_present(retired, live);
                }
            } else if phase == "cleanup" {
                platform::rename_synced(&paths.replacement_stage, &paths.live).unwrap();
                for (_, retired) in [shm, wal, main].into_iter().take(moved) {
                    sage_core::files::remove_synced(retired).unwrap();
                }
            }
            let case = format!("{phase} {moved}");
            let migrated = open_or_migrate(&paths.live).expect(&case);
            assert_current(&migrated, &case);
            assert!(user_rows(&migrated).contains("hello"), "{case}");
            assert!(!paths.has_replacement_artifact(), "{case}");
        }
    }
}

#[cfg(windows)]
fn rename_if_present(from: &Path, to: &Path) {
    if from.exists() {
        platform::rename_synced(from, to).unwrap();
    }
}

#[cfg(windows)]
fn create_replacement_stage(paths: &MigrationPaths) {
    let intent = build_intent::read_intent(paths).unwrap();
    stage_owner::create_bound_stage(
        &paths.replacement_stage,
        &paths.replacement_journal,
        &paths.replacement_stage_owner,
        &intent.nonce,
    )
    .unwrap();
}

#[cfg(windows)]
fn build_replacement_stage(paths: &MigrationPaths, backup: &VerifiedBackup) {
    let intent = build_intent::read_intent(paths).unwrap();
    build_replacement(paths, backup, &intent.nonce).unwrap();
}

#[cfg(windows)]
fn write_replacement_manifest(paths: &MigrationPaths, backup: VerifiedBackup) {
    let source_after = checkpoint_source(paths, &backup).unwrap();
    let stage = open_read_only(&paths.replacement_stage).unwrap();
    let manifest = ReplacementManifest::new(
        backup.source,
        source_after,
        backup.backup_file,
        file_fingerprint(&paths.replacement_stage).unwrap(),
        database_fingerprint(&stage).unwrap(),
    );
    write_stage(&paths.replacement_manifest, &manifest).unwrap();
}

#[cfg(windows)]
#[test]
fn a_corrupt_live_wal_is_rejected_unchanged() {
    let directory = TestDir::at_version(4);
    let paths = directory.paths();
    let _writer = write_in_wal(&paths.live, RENAME_PROJECT);
    let mut wal = fs::OpenOptions::new()
        .write(true)
        .open(&paths.live_wal)
        .unwrap();
    std::io::Write::write_all(&mut wal, b"CORRUPT!").unwrap();
    drop(wal);
    let before = [&paths.live, &paths.live_wal].map(|path| file_fingerprint(path).unwrap());
    assert!(open_or_migrate(&paths.live).is_err());
    let after = [&paths.live, &paths.live_wal].map(|path| file_fingerprint(path).unwrap());
    assert_eq!(before, after);
}

#[cfg(windows)]
#[test]
fn an_open_database_cannot_be_moved_until_its_anchor_drops() {
    let directory = TestDir::new();
    let path = directory.database();
    let moved = directory.0.join("moved.db");
    let (connection, anchor) = open_or_migrate(&path).unwrap().into_parts();
    assert!(fs::rename(&path, &moved).is_err());
    drop(connection);
    assert!(fs::rename(&path, &moved).is_err());
    drop(anchor);
    fs::rename(&path, &moved).unwrap();
}

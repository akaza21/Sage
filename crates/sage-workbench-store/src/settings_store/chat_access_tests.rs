use super::*;
use sage_acp_protocol::access_mode::SessionAccessMode::{AcceptEdits, Ask, Auto, FullAccess, Plan};

fn store() -> SettingsStore {
    SettingsStore::in_memory().unwrap()
}

#[test]
fn a_confirmed_choice_persists_for_its_chat_only() {
    let directory = std::env::temp_dir().join(format!("sage-chat-access-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("settings.sqlite");
    let store = SettingsStore::open(&path).unwrap();
    let token = store
        .prepare_chat_access("session-a", FullAccess, 1_000)
        .unwrap();
    store
        .grant_chat_access("session-a", FullAccess, &token, 2_000)
        .unwrap();
    store.set_chat_access("session-b", Plan, 2_000).unwrap();
    drop(store);
    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.chat_access("session-a").unwrap(), Some(FullAccess));
    assert_eq!(store.chat_access("session-b").unwrap(), Some(Plan));
    assert_eq!(store.chat_access("session-c").unwrap(), None);

    assert!(store.clear_chat_access("session-a").unwrap());
    assert!(!store.clear_chat_access("session-a").unwrap());
    assert_eq!(store.chat_access("session-a").unwrap(), None);

    drop(store);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn full_access_needs_a_token_and_others_replace_it() {
    let store = store();
    assert!(store.set_chat_access("session-a", FullAccess, 1).is_err());
    for mode in [Ask, AcceptEdits, Plan, Auto] {
        assert!(store.prepare_chat_access("session-a", mode, 1).is_err());
    }
    let token = store
        .prepare_chat_access("session-a", FullAccess, 1)
        .unwrap();
    store
        .grant_chat_access("session-a", FullAccess, &token, 2)
        .unwrap();
    assert_eq!(store.chat_access("session-a").unwrap(), Some(FullAccess));

    store.set_chat_access("session-a", Auto, 3).unwrap();
    assert_eq!(store.chat_access("session-a").unwrap(), Some(Auto));
    store.set_chat_access("session-a", Ask, 3).unwrap();
    assert_eq!(store.chat_access("session-a").unwrap(), Some(Ask));
}

#[test]
fn a_replayed_stale_foreign_or_mismatched_token_never_grants() {
    let store = store();

    assert!(
        store
            .grant_chat_access("session-a", FullAccess, "x", 1)
            .is_err()
    );
    let token = store
        .prepare_chat_access("session-a", FullAccess, 1_000)
        .unwrap();

    assert!(
        store
            .grant_chat_access("session-a", Auto, &token, 1_001)
            .is_err()
    );
    let token = store
        .prepare_chat_access("session-a", FullAccess, 1_000)
        .unwrap();

    assert!(
        store
            .grant_chat_access("session-b", FullAccess, &token, 1_001)
            .is_err()
    );

    assert!(
        store
            .grant_chat_access(
                "session-a",
                FullAccess,
                &token,
                1_000 + ACCESS_CONFIRMATION_MILLIS
            )
            .is_err()
    );
    assert_eq!(store.chat_access("session-a").unwrap(), None);

    let older = store
        .prepare_chat_access("session-a", FullAccess, 2_000)
        .unwrap();
    let newer = store
        .prepare_chat_access("session-a", FullAccess, 2_001)
        .unwrap();
    assert!(
        store
            .grant_chat_access("session-a", FullAccess, &older, 2_002)
            .is_err()
    );
    store
        .grant_chat_access("session-a", FullAccess, &newer, 2_002)
        .unwrap();

    store.set_chat_access("session-a", Ask, 2_003).unwrap();
    assert!(
        store
            .grant_chat_access("session-a", FullAccess, &newer, 2_004)
            .is_err()
    );
    assert_eq!(store.chat_access("session-a").unwrap(), Some(Ask));

    let open = store
        .prepare_chat_access("session-a", FullAccess, 3_000)
        .unwrap();
    store.set_chat_access("session-a", Plan, 3_001).unwrap();
    assert!(
        store
            .grant_chat_access("session-a", FullAccess, &open, 3_002)
            .is_err()
    );
}

#[test]
fn choices_and_confirmations_stay_bounded() {
    let store = store();
    for index in 0..(MAX_CHAT_ACCESS_CHOICES + 3) {
        store
            .set_chat_access(&format!("session-{index}"), Plan, index as i64)
            .unwrap();
    }
    let kept: i64 = store
        .lock()
        .query_row("SELECT COUNT(*) FROM chat_access_choices", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(kept as usize, MAX_CHAT_ACCESS_CHOICES);
    assert_eq!(store.chat_access("session-0").unwrap(), None);
    for index in 0..(MAX_PENDING_CONFIRMATIONS + 4) {
        store
            .prepare_chat_access(
                &format!("pending-{index}"),
                FullAccess,
                10_000 + index as i64,
            )
            .unwrap();
    }
    let pending: i64 = store
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM chat_access_confirmations",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending as usize, MAX_PENDING_CONFIRMATIONS);
    assert!(store.prepare_chat_access("", FullAccess, 1).is_err());
}

#[test]
fn an_unknown_stored_mode_reads_as_the_default() {
    let store = store();
    store
        .lock()
        .execute(
            "INSERT INTO chat_access_choices(session_id,mode,chosen_at,sequence)
             VALUES ('session-a','futureMode',1,1)",
            [],
        )
        .unwrap();
    let (mode, captured) =
        sage_test_support::test_diagnostics::capture_diagnostics(|| store.chat_access("session-a"));
    assert_eq!(mode.unwrap(), None);
    assert!(captured.contains("Unknown stored chat access mode"));
}

#[test]
fn choices_of_deleted_sessions_are_forgotten() {
    let store = store();
    let token = store.prepare_chat_access("gone", FullAccess, 1).unwrap();
    store
        .grant_chat_access("gone", FullAccess, &token, 2)
        .unwrap();
    store.set_chat_access("kept", Plan, 3).unwrap();
    store
        .prepare_chat_access("pending-gone", FullAccess, 4)
        .unwrap();
    let forgotten = store
        .retain_chat_access(|session| Ok(session == "kept"))
        .unwrap();
    assert_eq!(forgotten, 1);
    assert_eq!(store.chat_access("gone").unwrap(), None);
    assert_eq!(store.chat_access("kept").unwrap(), Some(Plan));
    let pending: i64 = store
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM chat_access_confirmations",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 0);

    assert!(
        store
            .retain_chat_access(|_| Err(AppError::InvalidRequest("busy".into())))
            .is_err()
    );
    assert_eq!(store.chat_access("kept").unwrap(), Some(Plan));
}

#[test]
fn a_pending_token_is_checked_without_being_spent() {
    let store = store();
    let token = store
        .prepare_chat_access("session-a", FullAccess, 1_000)
        .unwrap();
    let pending = |session: &str, mode, token: &str, now| {
        store
            .chat_access_pending(session, mode, token, now)
            .unwrap()
    };
    assert!(pending("session-a", FullAccess, &token, 1_500));

    assert!(pending("session-a", FullAccess, &token, 1_500));
    assert!(!pending("session-a", Auto, &token, 1_500));
    assert!(!pending("session-b", FullAccess, &token, 1_500));
    assert!(!pending("session-a", FullAccess, "other", 1_500));
    let expiry = 1_000 + ACCESS_CONFIRMATION_MILLIS;
    assert!(!pending("session-a", FullAccess, &token, expiry));
    store
        .grant_chat_access("session-a", FullAccess, &token, 2_000)
        .unwrap();
    assert!(!pending("session-a", FullAccess, &token, 2_000));
}

#[test]
fn a_session_carries_its_predecessors_narrower_mode_only() {
    use sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite;
    let store = store();
    store.set_chat_access("failed", WorkspaceWrite, 1).unwrap();
    assert_eq!(
        store.carry_chat_access("failed", "next", 2).unwrap(),
        Some(WorkspaceWrite)
    );
    assert_eq!(store.chat_access("next").unwrap(), Some(WorkspaceWrite));

    store.set_chat_access("drafted", Ask, 3).unwrap();
    assert_eq!(
        store.carry_chat_access("failed", "drafted", 4).unwrap(),
        None
    );
    assert_eq!(store.chat_access("drafted").unwrap(), Some(Ask));

    let token = store.prepare_chat_access("full", FullAccess, 5).unwrap();
    store
        .grant_chat_access("full", FullAccess, &token, 6)
        .unwrap();
    assert_eq!(
        store.carry_chat_access("full", "after-full", 7).unwrap(),
        None
    );
    assert_eq!(store.chat_access("after-full").unwrap(), None);
    assert_eq!(
        store.carry_chat_access("none", "after-none", 8).unwrap(),
        None
    );
}

#[test]
fn draft_access_choice_seeds_non_permissive_mode_and_gates_permissive_modes() {
    use crate::DraftSeedOutcome;
    use sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite;

    let store = store();
    store
        .set_chat_draft_access("chat-1", "pi-rpc", WorkspaceWrite, 100)
        .unwrap();
    let draft = store.chat_draft_access("chat-1").unwrap().unwrap();
    assert_eq!(draft.binding_id, "pi-rpc");
    assert_eq!(draft.mode, WorkspaceWrite);

    // Mismatched binding does not seed.
    assert_eq!(
        store
            .seed_session_from_draft_access("chat-1", "session-1", "codex-app-server", 101)
            .unwrap(),
        DraftSeedOutcome::None
    );
    assert_eq!(store.chat_access("session-1").unwrap(), None);

    // Matching binding applies non-permissive draft and clears draft row.
    assert_eq!(
        store
            .seed_session_from_draft_access("chat-1", "session-1", "pi-rpc", 102)
            .unwrap(),
        DraftSeedOutcome::Applied(WorkspaceWrite)
    );
    assert_eq!(
        store.chat_access("session-1").unwrap(),
        Some(WorkspaceWrite)
    );
    assert_eq!(store.chat_draft_access("chat-1").unwrap(), None);

    // Permissive draft NEVER writes chat_access_choices directly — requires confirmation!
    store
        .set_chat_draft_access("chat-2", "codex-app-server", FullAccess, 200)
        .unwrap();
    assert_eq!(
        store
            .seed_session_from_draft_access("chat-2", "session-2", "codex-app-server", 201)
            .unwrap(),
        DraftSeedOutcome::RequiresConfirmation(FullAccess)
    );
    assert_eq!(store.chat_access("session-2").unwrap(), None);
    assert!(store.chat_draft_access("chat-2").unwrap().is_some());
}

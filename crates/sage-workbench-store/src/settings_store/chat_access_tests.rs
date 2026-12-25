use super::*;
use sage_acp_protocol::access_mode::SessionAccessMode::{
    Ask, Auto, FullAccess, Plan, WorkspaceWrite,
};

fn store() -> SettingsStore {
    SettingsStore::in_memory().unwrap()
}

fn grant_full_access(store: &SettingsStore, session: &str) {
    let token = store.prepare_chat_access(session, FullAccess, 1).unwrap();
    store
        .grant_chat_access(session, FullAccess, &token, 2)
        .unwrap();
}

#[test]
fn a_confirmed_choice_persists_for_its_chat_only() {
    let directory = sage_test_support::TestTempDir::new("sage-chat-access");
    let path = directory.join("settings.sqlite");
    let store = SettingsStore::open(&path).unwrap();
    grant_full_access(&store, "session-a");
    store.set_chat_access("session-b", Plan, 2).unwrap();
    drop(store);
    let store = SettingsStore::open(&path).unwrap();
    assert_eq!(store.chat_access("session-a").unwrap(), Some(FullAccess));
    assert_eq!(store.chat_access("session-b").unwrap(), Some(Plan));
    assert_eq!(store.chat_access("session-c").unwrap(), None);
}

#[test]
fn full_access_needs_its_own_fresh_unused_confirmation() {
    let store = store();
    let prepare = |now| {
        store
            .prepare_chat_access("session-a", FullAccess, now)
            .unwrap()
    };
    let refused = |session: &str, mode, token: &str, now, case: &str| {
        let granted = store.grant_chat_access(session, mode, token, now);
        assert!(granted.is_err(), "{case} grants");
    };
    assert!(store.set_chat_access("session-a", FullAccess, 1).is_err());
    let older = prepare(1_000);
    let token = prepare(1_001);
    let expiry = 1_001 + ACCESS_CONFIRMATION_MILLIS;
    refused("session-a", FullAccess, &older, 1_002, "replaced token");
    refused("session-a", FullAccess, "other", 1_002, "unknown token");
    refused("session-a", Auto, &token, 1_002, "other mode");
    refused("session-b", FullAccess, &token, 1_002, "other chat");
    refused("session-a", FullAccess, &token, expiry, "expired token");
    assert_eq!(store.chat_access("session-a").unwrap(), None);

    store
        .grant_chat_access("session-a", FullAccess, &token, 1_003)
        .unwrap();
    assert_eq!(store.chat_access("session-a").unwrap(), Some(FullAccess));
    store.set_chat_access("session-a", Ask, 1_004).unwrap();
    refused("session-a", FullAccess, &token, 1_005, "used token");

    let open = prepare(2_000);
    store.set_chat_access("session-a", Plan, 2_001).unwrap();
    refused("session-a", FullAccess, &open, 2_002, "withdrawn token");
    assert_eq!(store.chat_access("session-a").unwrap(), Some(Plan));
}

#[test]
fn only_the_newest_choices_are_kept_and_unknown_modes_read_as_the_default() {
    let store = store();
    for index in 0..=MAX_CHAT_ACCESS_CHOICES {
        store
            .set_chat_access(&format!("session-{index}"), Plan, 1)
            .unwrap();
    }
    assert_eq!(store.chat_access("session-0").unwrap(), None);
    assert_eq!(store.chat_access("session-1").unwrap(), Some(Plan));
    store
        .lock()
        .execute("UPDATE chat_access_choices SET mode='futureMode'", [])
        .unwrap();
    assert_eq!(store.chat_access("session-1").unwrap(), None);
}

#[test]
fn choices_and_confirmations_of_deleted_sessions_are_forgotten() {
    let store = store();
    grant_full_access(&store, "gone");
    store.set_chat_access("kept", Plan, 3).unwrap();
    let token = store
        .prepare_chat_access("pending-gone", FullAccess, 4)
        .unwrap();
    let failed = store.retain_chat_access(|_| Err(AppError::InvalidRequest("busy".into())));
    assert!(failed.is_err());
    assert_eq!(store.chat_access("gone").unwrap(), Some(FullAccess));

    let forgotten = store.retain_chat_access(|session| Ok(session == "kept"));
    assert_eq!(forgotten.unwrap(), 1);
    assert_eq!(store.chat_access("gone").unwrap(), None);
    assert_eq!(store.chat_access("kept").unwrap(), Some(Plan));
    let granted = store.grant_chat_access("pending-gone", FullAccess, &token, 5);
    assert!(granted.is_err());
}

#[test]
fn a_session_carries_its_predecessors_narrower_mode_only() {
    let store = store();
    store.set_chat_access("failed", WorkspaceWrite, 1).unwrap();
    store.set_chat_access("drafted", Ask, 3).unwrap();
    grant_full_access(&store, "full");
    for (earlier, session, carried, stored) in [
        ("failed", "next", Some(WorkspaceWrite), Some(WorkspaceWrite)),
        ("failed", "drafted", None, Some(Ask)),
        ("full", "after-full", None, None),
        ("none", "after-none", None, None),
    ] {
        let result = store.carry_chat_access(earlier, session, 7).unwrap();
        assert_eq!(result, carried, "{earlier} to {session}");
        assert_eq!(store.chat_access(session).unwrap(), stored, "{session}");
    }
}

#[test]
fn a_draft_choice_is_kept_with_its_harness() {
    let store = store();
    store
        .set_chat_draft_access("chat-1", "pi-rpc", WorkspaceWrite, 100)
        .unwrap();
    let draft = store.chat_draft_access("chat-1").unwrap().unwrap();
    assert_eq!((&*draft.binding_id, draft.mode), ("pi-rpc", WorkspaceWrite));
}

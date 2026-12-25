use super::create::MAX_PROJECT_NAME_CHARS;
use super::*;
use crate::project_registry::create::ProjectCreateStore;
use crate::test_support::{TestProject, empty_database, find_tab};
use crate::workbench::persistence::store::WorkbenchStore;
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_domain::project::ProjectSwitchRequest;
use sage_project::MAX_PROJECTS;
use std::fs;

#[cfg(windows)]
#[test]
fn windows_root_identity_ignores_prefix_and_case_but_not_special_names() {
    for (ordinary, verbatim) in [
        (r"C:\root", r"\\?\C:\root"),
        (r"\\server\share\root", r"\\?\UNC\server\share\root"),
    ] {
        let long = format!(r"\{}", "component".repeat(8)).repeat(4);
        for suffix in ["", long.as_str()] {
            assert_eq!(
                conservative_overlap_key(Path::new(&format!("{ordinary}{suffix}"))),
                conservative_overlap_key(Path::new(&format!("{verbatim}{suffix}")))
            );
        }
        let literal =
            |suffix: &str| conservative_overlap_key(Path::new(&format!(r"{verbatim}\{suffix}")));
        for special in ["name.", "name ", "NUL", r".\name", r"name\..\other"] {
            assert_ne!(literal(special), literal("name"), "{special}");
        }
        assert_eq!(literal("NAME"), literal("name"));
    }
}

#[cfg(windows)]
#[test]
fn a_root_saved_with_a_verbatim_path_cannot_be_added_twice() {
    let store = TestProject::new();
    let root = store.folders.root("root");
    let canonical = root.canonicalize().unwrap();
    store.execute(
        "UPDATE project_roots SET absolute_path=?1,canonical_key=?2",
        params![
            canonical.to_str().unwrap(),
            canonical.to_string_lossy().to_lowercase()
        ],
    );
    assert!(store.database.add_project_root(&store.id, &root).is_err());
    store
        .database
        .add_project_root(&store.id, &store.folders.root("second"))
        .unwrap();
    assert_eq!(store.database.root_records(&store.id).unwrap().len(), 2);
}

#[test]
fn roots_may_nest_but_not_repeat_or_exceed_the_limit() {
    let store = TestProject::new();
    let add = |name: &str| {
        store
            .database
            .add_project_root(&store.id, &store.folders.root(name))
    };
    assert!(add("root").is_err());
    for index in 1..MAX_ROOTS_PER_PROJECT {
        add(&format!("root/nested-{index}")).unwrap();
    }
    assert!(add("overflow").is_err());
    fs::remove_dir_all(store.folders.root("root/nested-1")).unwrap();

    let roots = store.database.project_summary(&store.id).unwrap().roots;
    assert_eq!(roots.len(), MAX_ROOTS_PER_PROJECT as usize);
    assert_eq!(roots[0].availability, "available");
    assert_eq!(roots[1].availability, "missing");
}

#[test]
fn a_full_registry_refuses_another_project() {
    let store = TestProject::new();
    for index in 1..MAX_PROJECTS {
        store.add_project(&format!("project-{index}"));
    }
    let overflow = store.folders.root("overflow");
    assert!(store.database.create_project_with_chat(&overflow).is_err());
    assert_eq!(store.database.project_count().unwrap(), MAX_PROJECTS);
}

#[test]
fn a_missing_active_project_falls_back_to_an_existing_one() {
    let store = TestProject::new();
    store.execute("UPDATE app_state SET active_project_id='missing'", []);
    assert_eq!(store.snapshot().project.unwrap().id, store.id);
    assert_eq!(
        store.database.active_project_id().unwrap().as_ref(),
        Some(&store.id)
    );
}

#[test]
fn stale_project_intents_are_refused_without_mutation() {
    let store = TestProject::new();
    let stale_layout = store.layout();
    let open = store.add_project("open");
    let before = store.snapshot_json();
    let folder = store.folders.root("stale");

    let created = store.database.create_named_project_if_active(
        "Stale",
        std::slice::from_ref(&folder),
        Some(&store.id),
    );
    assert!(created.is_err());
    assert!(store.database.add_project_root(&store.id, &folder).is_err());
    let switched = store.database.switch_project(&ProjectSwitchRequest {
        target_project_id: store.id.clone(),
        current_layout: Some(stale_layout),
    });
    assert!(switched.is_err());
    assert_eq!(store.snapshot_json(), before);
    assert_eq!(store.snapshot().project.unwrap().id, open.id);
}

#[test]
fn a_folder_stays_usable_by_its_own_project_only_after_another_opens() {
    let store = TestProject::new();
    let opened = store.add_project("opened");
    let project = SageProjectId::parse(&store.id).unwrap();
    let generation = ProjectGeneration::new(1).unwrap();
    for (root, allowed) in [(&store.root_id, true), (&opened.roots[0].id, false)] {
        let root = SageRootId::parse(root.clone()).unwrap();
        let authority = store
            .database
            .project_root_authority_for(&project, generation, &root);
        assert_eq!(authority.is_ok(), allowed);
    }
}

#[test]
fn a_named_project_keeps_its_folders_in_order_and_bad_ones_are_refused() {
    let database = empty_database();
    let folders = sage_test_support::factories::TestFolders::new("sage-projects");
    let web = folders.root("web");
    for (name, roots) in [
        ("   ", vec![]),
        ("tab\tname", vec![]),
        (&*"x".repeat(MAX_PROJECT_NAME_CHARS + 1), vec![]),
        ("Dup", vec![web.clone(), web.join(".")]),
    ] {
        let created = database.create_named_project_if_active(name, &roots, None);
        assert!(created.is_err(), "{name:?} should be rejected");
    }
    assert_eq!(database.project_count().unwrap(), 0);

    let project = database
        .create_named_project_if_active("  Client work  ", &[web, folders.root("api")], None)
        .unwrap();
    assert_eq!(project.name, "Client work");
    let names: Vec<_> = project.roots.iter().map(|root| &root.name).collect();
    assert_eq!(names, ["web", "api"]);
    assert_eq!(
        database.active_project_id().unwrap().as_ref(),
        Some(&project.id)
    );
}

#[test]
fn a_background_project_lists_its_pin_then_its_newest_and_first_chats() {
    let store = TestProject::new();
    let mut chats = vec![store.chat_id.clone()];
    for _ in 0..19 {
        chats.push(store.add_chat());
    }
    for (updated_at, chat) in (1_i64..).zip(&chats) {
        store.execute(
            "UPDATE chats SET updated_at=?2 WHERE id=?1",
            params![chat, updated_at],
        );
    }
    store.execute(
        "UPDATE workbench_tabs SET pinned=1 WHERE id=?1",
        [&chats[9]],
    );
    assert_eq!(store.listed(&store.id).rail_chats[0].id, chats[9]);
    store.add_project("open");

    let listed = store.listed(&store.id).rail_chats;
    let listed: Vec<_> = listed.into_iter().map(|chat| chat.id).collect();
    let newest = chats[13..].iter().rev();
    let expected: Vec<_> = std::iter::once(&chats[9])
        .chain(newest)
        .chain(&chats[..7])
        .collect();
    assert_eq!(listed.iter().collect::<Vec<_>>(), expected);
}

#[test]
fn a_chat_finishes_with_its_last_turn_not_with_later_bookkeeping() {
    let store = TestProject::new();
    let owner = params![store.id, store.chat_id];
    store.execute(
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
         capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
         VALUES('session',?1,?2,0,'codex-app-server',printf('%064d',0),'{}','ready','hot',0,0,0,1,1)",
        owner,
    );
    store.execute(
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,started_at)
         VALUES(?1,?2,'session',1,'running',1)",
        owner,
    );
    store.execute(
        "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
         item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         VALUES(?1,?2,'session',2,0,0,0,0,0,0)",
        owner,
    );
    for (ordinal, terminal_at) in [(0, 2_000), (1, 5_000)] {
        store.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
             state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('turn-'||?3,?1,?2,'session',1,?3,'turn-'||?3,'completed','correlated',0,1,?4,?4)",
            params![store.id, store.chat_id, ordinal, terminal_at],
        );
    }
    store.execute("UPDATE chats SET updated_at=9000", []);

    let expected = (Some(9_000), Some(5_000));
    let snapshot = store.snapshot();
    let tab = find_tab(&snapshot.tabs, &store.chat_id);
    assert_eq!((tab.updated_at, tab.finished_at), expected);
    let row = &store.listed(&store.id).rail_chats[0];
    assert_eq!((row.updated_at, row.finished_at), expected);
}

#[test]
fn the_project_list_keeps_its_order_when_another_project_opens() {
    let store = TestProject::new();
    for (created_at, name) in [(2, "second"), (3, "third")] {
        let project = store.add_project(name);
        store.execute(
            "UPDATE projects SET created_at=?2 WHERE id=?1",
            params![project.id, created_at],
        );
    }
    store.execute("UPDATE projects SET created_at=1 WHERE id=?1", [&store.id]);
    let names = || -> Vec<String> {
        let projects = store.database.project_list().unwrap();
        projects.into_iter().map(|project| project.name).collect()
    };
    assert_eq!(names(), ["third", "second", "root"]);
    store.switch_to(&store.id);
    assert_eq!(names(), ["third", "second", "root"]);
}

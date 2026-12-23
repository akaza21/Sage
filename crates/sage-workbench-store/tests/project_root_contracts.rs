use std::time::Duration;

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_acp_store::open_migrated_database;
use sage_db::{database::DatabaseOptions, physical_storage::StorageLimits};
use sage_workbench_store::{ProjectCreateStore, ProjectRegistryStore};

#[test]
fn a_project_folder_stays_usable_after_another_project_opens() {
    let dir = sage_test_support::temp_dir::TestTempDir::new("sage-project-root");
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    let db = open_migrated_database(&dir.join("sage.db"), options).unwrap();
    let [left, opened] = ["left", "opened"].map(|name| {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        db.create_project_from_root(&folder.canonicalize().unwrap())
            .unwrap()
    });
    assert_eq!(db.active_project_id().unwrap(), Some(opened.id.clone()));

    let project = SageProjectId::parse(left.id).unwrap();
    let generation = ProjectGeneration::new(1).unwrap();
    let own_root = SageRootId::parse(left.roots[0].id.clone()).unwrap();
    let other_root = SageRootId::parse(opened.roots[0].id.clone()).unwrap();

    assert!(
        db.project_root_authority_for(&project, generation, &own_root)
            .is_ok()
    );
    assert!(
        db.project_root_authority_for(&project, generation, &other_root)
            .is_err()
    );
}

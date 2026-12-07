use sage_acp_protocol::{intent::CapabilitySnapshotV1, scheduler::RuntimeOwner};
use sage_acp_store::store::test_fixtures::{self, Fixture};
use sage_db::database::Database;

use sage_acp_runtime::{ActiveTurnIntent, PumpIntent};

fn database_from(connection: &rusqlite::Connection) -> Database {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    rusqlite::backup::Backup::new(connection, &mut database.connection())
        .unwrap()
        .run_to_completion(100, std::time::Duration::ZERO, None)
        .unwrap();
    database
}

fn scheduled(fixture: Fixture) -> (Database, PumpIntent) {
    let database = database_from(&fixture.connection);
    let owner = fixture.owner;
    let intent = PumpIntent {
        project_id: owner.project_id,
        chat_id: owner.chat_id,
        session_id: owner.session_id,
        external_session_id: owner.external_session_id,
        runtime_epoch: owner.runtime_epoch,
        binding_digest: [0xaa; 32],
        active_turn: ActiveTurnIntent::store_minted(owner.turn_id).unwrap(),
    };
    (database, intent)
}

pub(crate) fn title_fixture() -> (Database, PumpIntent) {
    scheduled(test_fixtures::completed())
}

pub(crate) fn running_title_fixture() -> (Database, PumpIntent) {
    scheduled(test_fixtures::running_turn())
}

pub(crate) fn activating_fixture() -> (
    Database,
    RuntimeOwner,
    CapabilitySnapshotV1,
    impl Fn(&mut rusqlite::Connection),
) {
    let (connection, owner, negotiated, complete) = test_fixtures::activating();
    (database_from(&connection), owner, negotiated, complete)
}

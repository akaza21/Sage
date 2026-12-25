use std::{future::Future, path::Path};

use sage_core::error::AppResult;
use sage_db::database::Database;

#[cfg(test)]
pub mod idle_engine;
#[cfg(test)]
pub mod rewind_history;
mod seed;
#[cfg(test)]
pub mod turn_undo_fixture;
pub use seed::{SeededProject, create_chat, create_project_with_chat};

pub fn block_on<F: Future>(future: F) -> F::Output {
    sage_core::rt::block_on(future)
}

pub fn open_database(path: &Path) -> AppResult<Database> {
    sage_acp_store::test_database::open_database(path)
}

#[cfg(test)]
pub fn prepare_turn(
    owner: &sage_acp_protocol::scheduler::RuntimeOwner,
) -> sage_acp_store::PrepareTurnCommand {
    use sage_acp_protocol::contract::{ClientIntentId, ProjectGeneration, ProjectionRevision};
    sage_acp_store::PrepareTurnCommand {
        project_id: owner.project_id.clone(),
        project_generation: ProjectGeneration::new(1).unwrap(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        expected_projection_revision: ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::new(),
        prompt: sage_acp_core::Prompt::new("prompt", "hello").unwrap(),
        now_millis: sage_core::time::now_millis(),
    }
}

use std::time::Duration;

use sage_acp_store::store::{StoreError, workspace_queries};

use super::{jobs, snapshot, untracked_json};

pub(crate) fn freeze_session_for_test(
    connection: &rusqlite::Connection,
    session: &str,
) -> Result<(), StoreError> {
    let pending = jobs(
        session,
        workspace_queries::pending_workspace_captures(connection, session)?,
    );
    for job in pending {
        super::super::cancel_background_capture(&job.session, &job.key);
        let json = snapshot(&job, Duration::from_secs(5))?;
        workspace_queries::save_terminal_workspace_json(
            connection,
            &job.session,
            &job.key,
            &json,
            &untracked_json()?,
        )?;
    }
    Ok(())
}

use std::time::Duration;

use sage_acp_store::StoreError;

use super::{jobs, snapshot, untracked_json};

pub(crate) fn freeze_session_for_test(
    database: &sage_db::database::Database,
    session: &str,
) -> Result<(), StoreError> {
    let pending = jobs(
        session,
        sage_acp_store::pending_workspace_captures(&database.connection(), session)?,
    );
    for job in pending {
        super::super::cancel_background_capture(&job.session, &job.key);
        let json = snapshot(&job, Duration::from_secs(5))?;
        sage_acp_store::save_terminal_workspace_json(
            database,
            &job.session,
            &job.key,
            &json,
            &untracked_json()?,
        )?;
    }
    Ok(())
}

pub(crate) mod archive;
pub(crate) mod fork;
pub(crate) mod lifecycle;
pub(crate) mod move_chat;
pub(crate) mod pin;
pub(crate) mod purge;
pub(crate) mod read_state;
pub(crate) mod search;

use sage_acp_store::MAX_RESTORED_TABS;
use sage_core::error::AppError;

pub(crate) fn project_is_full() -> AppError {
    AppError::ResourceLimit(format!(
        "This project is full. It can hold {MAX_RESTORED_TABS} chats and open files. \
         Archive a thread or close a file you no longer need, then try again."
    ))
}

#[cfg(all(feature = "browser-bridge", debug_assertions))]
pub(crate) use crate::acp::core::system_browser::open_dev_bridge;
pub(crate) use crate::acp::core::system_browser::{available, open_https};

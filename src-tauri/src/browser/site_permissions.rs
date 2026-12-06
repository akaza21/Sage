pub(crate) mod commands;
#[cfg(windows)]
mod native;

#[cfg(windows)]
pub(super) use native::{
    cancel_tab_native, deny_navigation_native, document_committed_native,
    navigation_settled_native, register_native, resolve_native,
};
pub(crate) use sage_browser::site_permissions::*;

#[cfg(test)]
#[path = "site_permissions/store_tests.rs"]
mod store_tests;

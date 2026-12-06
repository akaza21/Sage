pub mod claude;
pub mod codex;
pub mod pi;
pub mod standard_acp;
pub use crate::core::{adapter, characterisation, release_version};
pub mod runtime {
    pub use sage_acp_core::runtime::{
        CatalogLane, LaunchableRuntime, NoCatalogLane, NoTitleLane, RuntimeFactory, TitleLane,
    };
    pub type NativeRuntime = sage_acp_core::runtime::NativeRuntime<
        crate::service::chat_title::TitleScheduler,
        crate::service::catalog_capabilities::CatalogCapabilities,
    >;
}
#[cfg(test)]
pub(crate) use crate::{wire_contract, wire_replay};

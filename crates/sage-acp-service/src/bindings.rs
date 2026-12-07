#[cfg(test)]
mod claude;
#[cfg(test)]
mod codex;
#[cfg(test)]
mod pi;
#[cfg(test)]
mod standard_acp;

pub(crate) mod runtime {
    pub(crate) type NativeRuntime = sage_acp_core::runtime::NativeRuntime<
        sage_acp_runtime::chat_title::TitleScheduler,
        crate::service::catalog_capabilities::CatalogCapabilities,
    >;
}
#[cfg(test)]
pub(crate) use crate::{wire_contract, wire_replay};

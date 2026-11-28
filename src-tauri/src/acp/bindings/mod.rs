pub(crate) mod access_policy;
pub(crate) mod adapter;
pub(crate) mod characterisation;
pub(crate) mod claude;
#[expect(
    dead_code,
    unused_imports,
    reason = "the pinned-package Codex admission and its managed provisioning are unused since Codex runs from the installed CLI; they are removed in their own change"
)]
pub(crate) mod codex;
pub(crate) mod command_summary;
pub(crate) mod node_engine;
pub(crate) mod pi;
pub(crate) mod registry;
pub(crate) mod release_version;
pub(crate) mod runtime;
pub(crate) mod session_title;
pub(crate) mod standard_acp;
#[cfg(test)]
pub(crate) mod wire_contract;
#[cfg(test)]
pub(crate) mod wire_replay;

//! Cooperative WSL process ownership for the admitted local Codex CLI.
//!
//! Windows retains the production Job-object tree collector. This bounded
//! beta path deliberately owns only the direct app-server process, and is
//! represented as `TrustedCooperativeTree` in the launch contract.

pub(super) mod root;
mod spawn;

pub(super) use spawn::create;

#[cfg(test)]
mod tests;

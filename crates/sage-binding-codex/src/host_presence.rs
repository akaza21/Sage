use std::path::{Path, PathBuf};

use sage_acp_core::{authentic_harness_file, path_candidates_for_basename};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexHostPresence {
    Absent,
    Present,
}

impl CodexHostPresence {
    pub fn is_present(self) -> bool {
        matches!(self, Self::Present)
    }
}

pub(crate) fn expected_codex_basename() -> &'static str {
    if cfg!(windows) { "codex.exe" } else { "codex" }
}

pub fn observe_codex_host_presence() -> CodexHostPresence {
    observe_codex_host_presence_among(&path_candidates_for_basename(expected_codex_basename()))
}

pub(crate) fn observe_codex_host_presence_among(candidates: &[PathBuf]) -> CodexHostPresence {
    if candidates
        .iter()
        .any(|candidate| authentic_codex_file(candidate))
    {
        CodexHostPresence::Present
    } else {
        CodexHostPresence::Absent
    }
}

fn authentic_codex_file(path: &Path) -> bool {
    authentic_harness_file(path, expected_codex_basename())
}

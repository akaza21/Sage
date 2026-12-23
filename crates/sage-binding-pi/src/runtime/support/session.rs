use std::path::{Path, PathBuf};

use sage_acp_core::{AdapterEgress, AdapterEvent, AdapterRuntimeError};
use sage_acp_protocol::intent::ExternalId;

use super::super::{PiRuntime, RequestKind};
use crate::Operation;

type Reply = (Option<AdapterEvent>, Option<AdapterEgress>);

pub(super) const SESSION_DIR_SCAN_LIMIT: usize = 20_000;

impl PiRuntime {
    pub(in crate::runtime) fn begin_resume(
        &mut self,
        id: &ExternalId,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if !self.initialized || self.external_session.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        let dir = self
            .session_dir
            .as_deref()
            .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
        let path = session_path(dir, id.as_str(), SESSION_DIR_SCAN_LIMIT)
            .ok_or(AdapterRuntimeError::SessionNotFound)?
            .into_os_string()
            .into_string()
            .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        self.begin_one(
            Operation::Resume {
                session_id: id.as_str().to_owned(),
                path,
            },
            RequestKind::ResumeSession,
        )
    }

    pub(super) fn open_session(&mut self, id: String) -> Result<Reply, AdapterRuntimeError> {
        let external =
            ExternalId::new("piSessionId", id).map_err(|_| AdapterRuntimeError::Frame)?;
        self.commands = std::sync::Arc::default();
        self.commands_pending = false;
        self.commands_discovered = false;
        self.external_session = Some(external.clone());
        self.session_file = None;
        self.recent_cancelled_dialogs.clear();
        self.available_thinking.clear();
        self.refresh_thinking_after_model = true;
        self.thinking_hydration_failed = false;
        Ok((
            Some(AdapterEvent::SessionReady {
                id: self.identity(external, None, None),
                loaded: false,
            }),
            None,
        ))
    }
}

pub(super) fn session_path(dir: &Path, key: &str, limit: usize) -> Option<PathBuf> {
    if !crate::protocol::is_session_key(key) {
        return None;
    }
    if key.contains('_') {
        return Some(dir.join(format!("{key}.jsonl"))).filter(|path| path.is_file());
    }
    let name = format!("_{key}.jsonl");
    std::fs::read_dir(dir)
        .ok()?
        .take(limit)
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|file| file.ends_with(&name))
                && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
        .map(|entry| entry.path())
}

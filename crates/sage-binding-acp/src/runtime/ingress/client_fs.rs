use std::path::Path;

#[cfg(windows)]
use sage_workspace::atomic_write_windows::atomic_write;

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEvent, AdapterRuntimeError, EgressToken, HarnessReplyKind, MessageFields,
    OrAdapterError, json_bytes,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SafeText,
    intent::{ErrorKind, NormalizedPayload},
};
use sage_core::limits::{LIMITS, MAX_CLIENT_WRITE_BYTES};

use super::super::{StandardAcpRuntime, answer, permission_identity};
use super::created_file::target_absent;
use super::path::path_inside;

pub(super) const REFUSED: i32 = -32000;
pub(super) const INVALID_PARAMS: i32 = -32602;

impl StandardAcpRuntime {
    pub(super) fn ingest_client_fs_request(
        &mut self,
        value: Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let (_, _, wire_id) = permission_identity(value.get("id"))?;
        let mut events = Vec::new();
        let (outcome, kind) = match value.text("method") {
            Some("fs/read_text_file") => {
                let outcome = match self.read_client_file(&value) {
                    Ok(content) => {
                        let content = json!({"content": content});
                        let reply = json!({"jsonrpc": "2.0", "id": wire_id, "result": content});
                        json_bytes(&reply)
                            .filter(|bytes| *bytes <= LIMITS.wire.frame_bytes as usize)
                            .map(|_| content)
                            .ok_or((REFUSED, "Response too large; use line/limit"))
                    }
                    Err(INVALID_PARAMS) => Err((INVALID_PARAMS, "Invalid params")),
                    Err(code) => Err((code, "Request refused")),
                };
                (outcome, HarnessReplyKind::FsRead)
            }
            Some("fs/write_text_file") => {
                let written = self.write_client_file(&value);
                if let Err(code) = written {
                    let reason = if code == INVALID_PARAMS {
                        "malformed or oversized request."
                    } else {
                        "no current single-use approval for the sole pending tool and target, or filesystem safety check failed."
                    };
                    let label = self.profile.agent_label;
                    let message = format!("{label} client file write refused: {reason}");
                    events.push(AdapterEvent::Error(NormalizedPayload::Error {
                        kind: Some(ErrorKind::Notice),
                        code: SafeText::new("errorCode", "clientFileWriteRefused").or_frame()?,
                        message: SafeText::new("errorMessage", &message).or_frame()?,
                        retryable: false,
                        reason: None,
                    }));
                }
                (
                    written
                        .map(|()| json!({}))
                        .map_err(|code| (code, "Request refused")),
                    HarnessReplyKind::FsWrite,
                )
            }
            _ => (
                Err((-32601, "Method not found")),
                HarnessReplyKind::Rejected,
            ),
        };
        let kind = if outcome.is_ok() {
            kind
        } else {
            HarnessReplyKind::Rejected
        };
        let egress = answer(&wire_id, outcome, EgressToken::harness_reply(kind))?;
        AdapterBatch::new(events, vec![egress])
    }

    fn write_client_file(&mut self, value: &Value) -> Result<(), i32> {
        if !self.profile.client_capabilities.write_text_file {
            return Err(REFUSED);
        }
        let params = value.object("params").ok_or(INVALID_PARAMS)?;
        let text = |name: &str| params.text(name).ok_or(INVALID_PARAMS);
        let (session, path, content) = (text("sessionId")?, text("path")?, text("content")?);
        if params.len() != 3 || content.len() > MAX_CLIENT_WRITE_BYTES {
            return Err(INVALID_PARAMS);
        }
        let active = self.active.as_ref().ok_or(REFUSED)?;
        let turn = active.turn.as_ref().ok_or(REFUSED)?;
        if active.external_id.as_str() != session
            || turn.access_mode == SessionAccessMode::ReadOnly
            || self.close_pending
            || self.safety_alerted
        {
            return Err(REFUSED);
        }
        let permission = self.permissions.values_mut().find(|record| {
            record.allow_written()
                && record.turn_request_id == turn.request_id
                && !record.client_write_used
                && record.approved_path.as_deref() == Some(Path::new(path))
        });
        let Some(permission) = permission else {
            return Err(refuse_write("noMatchingWrittenApproval", None));
        };
        if !active.translator.is_sole_pending_tool(&permission.tool_id) {
            return Err(refuse_write("notSolePendingTool", None));
        }
        if !path_inside(&self.workspace_root, path) {
            return Err(refuse_write("pathAdmission", None));
        }
        let created_file_written = permission.created_file_content.as_deref() == Some(content)
            && target_absent(Path::new(path));
        atomic_write(
            &self.workspace_root,
            self.workspace_identity,
            Path::new(path),
            content.as_bytes(),
        )
        .map_err(|error| refuse_write("atomicWrite", Some(error.kind())))?;
        permission.client_write_used = true;
        permission.created_file_written = created_file_written;
        Ok(())
    }
}

fn refuse_write(reason: &str, error_kind: Option<std::io::ErrorKind>) -> i32 {
    if std::env::var_os("SAGE_OPENCODE_FS_DIAGNOSTICS").is_some() {
        tracing::warn!(reason, ?error_kind, "OpenCode client file write refused");
    }
    REFUSED
}

#[cfg(not(windows))]
fn atomic_write(
    root: &Path,
    _identity: [u8; 24],
    path: &Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::{fs::OpenOptions, io::Write};
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let temp = parent.join(format!(".sage-acp-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        if !path_inside(root, path.to_str().ok_or(std::io::ErrorKind::InvalidInput)?) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

//! Replacing text in many files of a project, here or on another computer.

use std::sync::atomic::{AtomicBool, Ordering};

use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_host_runtime::{HostBackend as _, MAX_UNDO_BYTES};
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};

use super::remote_answers::on_wire;
use super::remote_hosts::transport::map_rpc_err;
use super::{BackendRuntime, ReplaceReport, ReplacedFile};

impl BackendRuntime {
    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
        cancel: &AtomicBool,
    ) -> AppResult<ReplaceReport> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_replace_in_files(host, project_id, spec, files, cancel);
        }
        self.inner
            .engine
            .replace_in_files(project_id, spec, files, MAX_UNDO_BYTES, cancel)
    }

    fn remote_replace_in_files(
        &self,
        host: HostId,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
        cancel: &AtomicBool,
    ) -> AppResult<ReplaceReport> {
        let spec = on_wire(spec)?;
        let mut report = ReplaceReport::default();
        let mut undo_bytes = 0;
        let mut files = files.into_iter();
        for (shown, fingerprint) in files.by_ref() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let matches = shown.replaced.iter();
            let op = WorkspaceOpRequest::ReplaceInFile {
                project_id: project_id.to_owned(),
                spec: spec.clone(),
                resource: shown.resource.clone(),
                matches: matches.map(|(&(line, at), &yes)| (line, at, yes)).collect(),
                fingerprint,
                undo_room: MAX_UNDO_BYTES.saturating_sub(undo_bytes),
            };
            match self.replace_in_remote_file(host, op) {
                Ok(done) => {
                    undo_bytes += done
                        .replaced
                        .iter()
                        .map(ReplacedFile::undo_bytes)
                        .sum::<usize>();
                    report.replaced.extend(done.replaced);
                    report.skipped.extend(done.skipped);
                }
                Err(HostRpcError::Disconnected { .. } | HostRpcError::Timeout { .. }) => {
                    let why =
                        "The other host stopped answering. This file may have changed. Check it.";
                    report.skipped.push((shown.resource, why.into()));
                    report.cancelled = true;
                    break;
                }
                Err(error) => report
                    .skipped
                    .push((shown.resource, map_rpc_err(error).public_message())),
            }
        }
        if report.cancelled && !cancel.load(Ordering::Relaxed) {
            let why = "Not replaced. The other host stopped answering.";
            let rest = files.map(|(shown, _)| (shown.resource, why.to_owned()));
            report.skipped.extend(rest);
        }
        Ok(report)
    }

    fn replace_in_remote_file(
        &self,
        host: HostId,
        op: WorkspaceOpRequest,
    ) -> Result<ReplaceReport, HostRpcError> {
        let invalid = |message| HostRpcError::InvalidRequest { message };
        let HostId::Remote(iid) = host else {
            return Err(invalid("This is not a remote project.".into()));
        };
        let entry = self
            .active_remote_by_instance(iid)
            .map_err(|message| HostRpcError::Disconnected { message })?;
        let client_id = &self.inner.remote_hosts.client_id;
        let call = entry.session.call(client_id, HostRequest::WorkspaceOp(op));
        match self.tokio_handle().block_on(call)? {
            HostResponse::WorkspaceOp(WorkspaceOpResponse::Value { json }) => {
                serde_json::from_value(json).map_err(|error| invalid(error.to_string()))
            }
            _ => Err(invalid("unexpected ReplaceInFile response".into())),
        }
    }

    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ReplacedFile, String)> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let undo = |file: ReplacedFile| {
                let undone = on_wire(&file).and_then(|sent| {
                    let project_id = project_id.to_owned();
                    let op = WorkspaceOpRequest::UndoReplace {
                        project_id,
                        file: sent,
                    };
                    self.remote_workspace_value::<Option<String>>(host, op)
                });
                let why = undone.unwrap_or_else(|error| Some(error.public_message()));
                why.map(|why| (file, why))
            };
            return files.into_iter().filter_map(undo).collect();
        }
        self.inner.engine.undo_replace(project_id, files)
    }
}

//! `HostId`-scoped session import and 1-click curated harness installation RPC routing.
//! Local calls offload onto Tokio's blocking pool so GPUI's foreground thread never stalls.

use sage_core::error::{AppError, AppResult};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    SessionOpRequest as Op, SessionOpResponse as Reply, WireHarnessInstallStatus,
    WireImportScanSummary, WireSessionImportStatus,
};

use super::BackendRuntime;
use super::host_router_session::unexpected;

fn bg_stopped() -> AppError {
    AppError::InvalidRequest("Background operation stopped unexpectedly.".into())
}

impl BackendRuntime {
    pub async fn scan_importable_sessions(
        &self,
        host_id: HostId,
        harnesses: Option<Vec<String>>,
        project_ids: Option<Vec<String>>,
    ) -> AppResult<WireImportScanSummary> {
        if host_id.is_local() {
            let engine = self.inner.engine.clone();
            return self
                .tokio_handle()
                .spawn_blocking(move || engine.scan_importable_sessions(harnesses, project_ids))
                .await
                .map_err(|_| bg_stopped())?;
        }
        match self
            .session_op_async(
                host_id,
                Op::ScanImportableSessions {
                    harnesses,
                    project_ids,
                },
            )
            .await?
        {
            Reply::ImportScan(summary) => Ok(summary),
            _ => Err(unexpected()),
        }
    }

    pub async fn start_session_import(
        &self,
        host_id: HostId,
        harnesses: Vec<String>,
        project_ids: Option<Vec<String>>,
        create_missing_projects: bool,
        include_deleted: bool,
    ) -> AppResult<WireSessionImportStatus> {
        if host_id.is_local() {
            let engine = self.inner.engine.clone();
            return self
                .tokio_handle()
                .spawn_blocking(move || {
                    engine.start_session_import(
                        harnesses,
                        project_ids,
                        create_missing_projects,
                        include_deleted,
                    )
                })
                .await
                .map_err(|_| bg_stopped())?;
        }
        match self
            .session_op_async(
                host_id,
                Op::StartSessionImport {
                    harnesses,
                    project_ids,
                    create_missing_projects,
                    include_deleted,
                },
            )
            .await?
        {
            Reply::SessionImportStatus(status) => Ok(status),
            _ => Err(unexpected()),
        }
    }

    pub async fn session_import_status(
        &self,
        host_id: HostId,
    ) -> AppResult<WireSessionImportStatus> {
        if host_id.is_local() {
            let engine = self.inner.engine.clone();
            return self
                .tokio_handle()
                .spawn_blocking(move || engine.session_import_status())
                .await
                .map_err(|_| bg_stopped());
        }
        match self
            .session_op_async(host_id, Op::GetSessionImportStatus)
            .await?
        {
            Reply::SessionImportStatus(status) => Ok(status),
            _ => Err(unexpected()),
        }
    }

    pub async fn cancel_session_import(
        &self,
        host_id: HostId,
        job_id: String,
    ) -> AppResult<WireSessionImportStatus> {
        if host_id.is_local() {
            let engine = self.inner.engine.clone();
            return self
                .tokio_handle()
                .spawn_blocking(move || engine.cancel_session_import(&job_id))
                .await
                .map_err(|_| bg_stopped());
        }
        match self
            .session_op_async(host_id, Op::CancelSessionImport { job_id })
            .await?
        {
            Reply::SessionImportStatus(status) => Ok(status),
            _ => Err(unexpected()),
        }
    }

    pub async fn install_harness(
        &self,
        host_id: HostId,
        harness_id: String,
    ) -> AppResult<WireHarnessInstallStatus> {
        if host_id.is_local() {
            let engine = self.inner.engine.clone();
            return self
                .tokio_handle()
                .spawn_blocking(move || engine.install_harness(&harness_id))
                .await
                .map_err(|_| bg_stopped())?;
        }
        match self
            .session_op_async(host_id, Op::InstallHarness { harness_id })
            .await?
        {
            Reply::HarnessInstallStarted(status) => Ok(status),
            _ => Err(unexpected()),
        }
    }

    pub async fn cancel_harness_install(
        &self,
        host_id: HostId,
        install_id: String,
    ) -> AppResult<()> {
        if host_id.is_local() {
            let engine = self.inner.engine.clone();
            return self
                .tokio_handle()
                .spawn_blocking(move || engine.cancel_harness_install(&install_id))
                .await
                .map_err(|_| bg_stopped());
        }
        self.session_op_async(host_id, Op::CancelHarnessInstall { install_id })
            .await
            .map(drop)
    }
}

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use lsp_types::{
    CancelParams, InitializeParams, InitializeResult, InitializedParams, NumberOrString,
    PublishDiagnosticsParams, ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind,
    Uri, WorkspaceFolder,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot};

use crate::client_protocol::{WorkspaceAnswers, client_capabilities, server_request_reply};
use crate::error::{LspError, Result};
use crate::spawn::{ContainedProcess, spawn_stdio_server};
use crate::start_failure::PrintedErrors;
use crate::transport::{
    IncomingMessage, RpcId, StdioTransport, encode_notification, encode_request, encode_response,
};
use crate::uri::path_to_uri_in_roots;

const DEFAULT_INIT_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_RPC_TIMEOUT: Duration = Duration::from_secs(2);
const SEND_FRAME_TIMEOUT: Duration = Duration::from_secs(2);
const EXIT_GRACE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct CancelHandle {
    inner: Arc<CancelInner>,
}

#[derive(Debug)]
struct CancelInner {
    cancelled: AtomicBool,
    notify: Notify,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CancelInner {
                cancelled: AtomicBool::new(false),
                notify: Notify::new(),
            }),
        }
    }

    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        self.inner.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        let notified = self.inner.notify.notified();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

impl Default for CancelHandle {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct PublishedDiagnostics {
    pub uri: Uri,
    pub version: Option<i32>,
    pub diagnostics: Vec<lsp_types::Diagnostic>,
}

type PendingMap = Arc<std::sync::Mutex<HashMap<RpcId, oneshot::Sender<Result<Value>>>>>;

pub struct LspClient {
    process: AsyncMutex<ContainedProcess>,
    outbound_tx: std::sync::Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    pending: PendingMap,
    next_id: AtomicI32,
    capabilities: ServerCapabilities,
    pid: Option<u32>,
    closed: Arc<AtomicBool>,
    closed_notify: Arc<Notify>,
    dispatch_task: tokio::task::JoinHandle<()>,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
}

impl LspClient {
    pub async fn start_and_initialize(
        program: &Path,
        args: &[OsString],
        workspace_root: &Path,
        env: &[(OsString, OsString)],
        init_options: Option<Value>,
        diagnostics_tx: Option<mpsc::Sender<PublishedDiagnostics>>,
    ) -> Result<Self> {
        let root_uri = path_to_uri_in_roots(workspace_root, &[workspace_root])?;
        let folder_name = workspace_root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_owned();
        let workspace_folders = vec![WorkspaceFolder {
            uri: root_uri,
            name: folder_name,
        }];

        let mut process = spawn_stdio_server(program, args, workspace_root, env)?;
        let pid = process.pid();
        let Some((stdin, stdout, stderr)) = process.take_stdio() else {
            return Err(LspError::Containment {
                detail: "failed to capture stdio handles".to_owned(),
            });
        };

        let printed = PrintedErrors::default();
        let stderr_task = stderr.map(|pipe| printed.follow(pipe));

        let transport = StdioTransport::start(stdin, stdout);
        let outbound_tx = transport.outbound_tx.clone();
        let pending: PendingMap = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let closed_notify = Arc::new(Notify::new());
        let dispatch_task = Self::spawn_dispatcher(
            transport,
            Arc::clone(&pending),
            outbound_tx.clone(),
            diagnostics_tx,
            WorkspaceAnswers {
                folders: workspace_folders.clone(),
                settings: init_options.clone().unwrap_or(Value::Null),
            },
            Arc::clone(&closed),
            Arc::clone(&closed_notify),
        );

        let mut client = Self {
            process: AsyncMutex::new(process),
            outbound_tx: std::sync::Mutex::new(Some(outbound_tx)),
            pending,
            next_id: AtomicI32::new(1),
            capabilities: ServerCapabilities::default(),
            pid,
            closed,
            closed_notify,
            dispatch_task,
            stderr_task,
        };

        let init_result = match client
            .send_initialize(workspace_folders, init_options)
            .await
        {
            Err(LspError::TransportClosed) => {
                let reading = client.stderr_task.as_mut();
                return Err(printed.into_failure(program, reading).await);
            }
            answer => answer?,
        };
        client.capabilities = init_result.capabilities;
        client
            .notify("initialized", Some(&InitializedParams {}))
            .await?;
        Ok(client)
    }

    fn spawn_dispatcher(
        mut transport: StdioTransport,
        pending: PendingMap,
        outbound_tx: mpsc::Sender<Vec<u8>>,
        diagnostics_tx: Option<mpsc::Sender<PublishedDiagnostics>>,
        workspace: WorkspaceAnswers,
        closed: Arc<AtomicBool>,
        closed_notify: Arc<Notify>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(msg) = transport.inbound_rx.recv().await {
                match msg {
                    IncomingMessage::Response { id, result, error } => {
                        let tx = sage_core::sync::lock(&pending).remove(&id);
                        if let Some(tx) = tx {
                            let res = if let Some(err) = error {
                                Err(LspError::Rpc {
                                    code: err.code,
                                    message: err.message,
                                })
                            } else {
                                Ok(result.unwrap_or(Value::Null))
                            };
                            let _ = tx.send(res);
                        }
                    }
                    IncomingMessage::Notification { method, params } => {
                        if method == "textDocument/publishDiagnostics"
                            && let Some(params) = params
                            && let Ok(parsed) =
                                serde_json::from_value::<PublishDiagnosticsParams>(params)
                            && let Some(tx) = &diagnostics_tx
                        {
                            let _ = tx
                                .send(PublishedDiagnostics {
                                    uri: parsed.uri,
                                    version: parsed.version,
                                    diagnostics: parsed.diagnostics,
                                })
                                .await;
                        }
                    }
                    IncomingMessage::ServerRequest { id, method, params } => {
                        let reply = server_request_reply(&method, params.as_ref(), &workspace);
                        if let Ok(frame) = encode_response(&id, Some(&reply), None) {
                            let _ = outbound_tx.send(frame).await;
                        }
                    }
                }
            }
            transport.abort_tasks();
            let mut map = sage_core::sync::lock(&pending);
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(LspError::TransportClosed));
            }
            drop(map);
            closed.store(true, Ordering::Release);
            closed_notify.notify_waiters();
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub async fn closed(&self) {
        if self.is_closed() {
            return;
        }
        let notified = self.closed_notify.notified();
        if self.is_closed() {
            return;
        }
        notified.await;
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn capabilities(&self) -> &ServerCapabilities {
        &self.capabilities
    }

    pub fn sync_kind(&self) -> TextDocumentSyncKind {
        match &self.capabilities.text_document_sync {
            Some(TextDocumentSyncCapability::Kind(kind)) => *kind,
            Some(TextDocumentSyncCapability::Options(opts)) => {
                opts.change.unwrap_or(TextDocumentSyncKind::FULL)
            }
            None => TextDocumentSyncKind::FULL,
        }
    }

    async fn send_initialize(
        &self,
        workspace_folders: Vec<WorkspaceFolder>,
        init_options: Option<Value>,
    ) -> Result<InitializeResult> {
        let params = InitializeParams {
            process_id: Some(std::process::id()),
            workspace_folders: Some(workspace_folders),
            initialization_options: init_options,
            capabilities: client_capabilities(),
            ..Default::default()
        };
        self.request("initialize", &params, DEFAULT_INIT_TIMEOUT, None)
            .await
    }

    pub async fn notify<P: Serialize>(&self, method: &str, params: Option<&P>) -> Result<()> {
        let val = params.map(serde_json::to_value).transpose()?;
        let frame = encode_notification(method, val.as_ref())?;
        self.send_frame(frame).await
    }

    pub async fn request<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
        timeout_dur: Duration,
        cancel: Option<&CancelHandle>,
    ) -> Result<R> {
        if cancel.is_some_and(CancelHandle::is_cancelled) {
            return Err(LspError::Cancelled);
        }
        let id_num = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = RpcId::Number(i64::from(id_num));
        let params_val = serde_json::to_value(params)?;
        let frame = encode_request(&id, method, Some(&params_val))?;
        let (tx, rx) = oneshot::channel();
        sage_core::sync::lock(&self.pending).insert(id.clone(), tx);
        if let Err(err) = self.send_frame(frame).await {
            sage_core::sync::lock(&self.pending).remove(&id);
            return Err(err);
        }

        let cancel_fut = async {
            if let Some(handle) = cancel {
                handle.cancelled().await;
            } else {
                std::future::pending::<()>().await;
            }
        };

        let value = tokio::select! {
            biased;
            () = cancel_fut => {
                sage_core::sync::lock(&self.pending).remove(&id);
                let _ = self.cancel_request(id_num).await;
                return Err(LspError::Cancelled);
            }
            res = tokio::time::timeout(timeout_dur, rx) => match res {
                Ok(Ok(inner)) => inner?,
                Ok(Err(_)) => return Err(LspError::TransportClosed),
                Err(_) => {
                    sage_core::sync::lock(&self.pending).remove(&id);
                    let _ = self.cancel_request(id_num).await;
                    return Err(LspError::Timeout {
                        secs: timeout_dur.as_secs(),
                    });
                }
            }
        };
        Ok(serde_json::from_value(value)?)
    }

    pub async fn cancel_request(&self, id: i32) -> Result<()> {
        let params = CancelParams {
            id: NumberOrString::Number(id),
        };
        self.notify("$/cancelRequest", Some(&params)).await
    }

    pub async fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.closed_notify.notify_waiters();
        let _ = tokio::time::timeout(SHUTDOWN_RPC_TIMEOUT, async {
            if self
                .request::<_, Value>("shutdown", &Value::Null, SHUTDOWN_RPC_TIMEOUT, None)
                .await
                .is_ok()
            {
                let _ = self.notify::<Value>("exit", None).await;
            }
        })
        .await;
        self.reap_handles(EXIT_GRACE).await;
    }

    pub async fn reap_after_crash(&self) {
        self.closed.store(true, Ordering::Release);
        self.closed_notify.notify_waiters();
        self.reap_handles(Duration::from_millis(50)).await;
    }

    async fn reap_handles(&self, grace: Duration) {
        {
            let mut tx = sage_core::sync::lock(&self.outbound_tx);
            drop(tx.take());
        }
        let mut proc = self.process.lock().await;
        proc.terminate_and_reap(grace).await;
        self.dispatch_task.abort();
        if let Some(err_task) = &self.stderr_task {
            err_task.abort();
        }
    }

    pub async fn is_process_tree_empty(&self) -> bool {
        self.process.lock().await.is_empty()
    }

    async fn send_frame(&self, frame: Vec<u8>) -> Result<()> {
        let tx = sage_core::sync::lock(&self.outbound_tx).clone();
        let Some(tx) = tx else {
            return Err(LspError::TransportClosed);
        };
        match tokio::time::timeout(SEND_FRAME_TIMEOUT, tx.send(frame)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => {
                self.closed.store(true, Ordering::Release);
                self.closed_notify.notify_waiters();
                Err(LspError::TransportClosed)
            }
            Err(_) => {
                self.closed.store(true, Ordering::Release);
                self.closed_notify.notify_waiters();
                Err(LspError::Timeout {
                    secs: SEND_FRAME_TIMEOUT.as_secs(),
                })
            }
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.dispatch_task.abort();
        if let Some(err_task) = &self.stderr_task {
            err_task.abort();
        }
        let mut tx = sage_core::sync::lock(&self.outbound_tx);
        drop(tx.take());
    }
}

use std::time::Duration;

use lsp_types::{
    CodeActionContext, CodeActionParams, CodeActionResponse, CompletionContext, CompletionParams,
    CompletionResponse, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DidSaveTextDocumentParams, DocumentSymbolParams,
    DocumentSymbolResponse, GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams,
    Position, Range, TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentPositionParams, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncSaveOptions, Uri, VersionedTextDocumentIdentifier,
};

use crate::client::{CancelHandle, LspClient};
use crate::error::Result;

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

impl LspClient {
    /// Returns `(supports_did_save, save_include_text)` derived from `InitializeResult`.
    pub fn save_options(&self) -> (bool, bool) {
        match &self.capabilities().text_document_sync {
            Some(TextDocumentSyncCapability::Options(opts)) => match &opts.save {
                Some(TextDocumentSyncSaveOptions::Supported(supported)) => (*supported, false),
                Some(TextDocumentSyncSaveOptions::SaveOptions(save)) => {
                    (true, save.include_text.unwrap_or(false))
                }
                None => (false, false),
            },
            Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::NONE)) | None => {
                (false, false)
            }
            Some(TextDocumentSyncCapability::Kind(_)) => (true, false),
        }
    }

    pub fn supports_did_save(&self) -> bool {
        self.save_options().0
    }

    pub fn save_include_text(&self) -> bool {
        self.save_options().1
    }

    pub async fn did_open(
        &self,
        uri: Uri,
        language_id: String,
        version: i32,
        text: String,
    ) -> Result<()> {
        let params = DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri,
                language_id,
                version,
                text,
            },
        };
        self.notify("textDocument/didOpen", Some(&params)).await
    }

    pub async fn did_change(
        &self,
        uri: Uri,
        version: i32,
        content_changes: Vec<TextDocumentContentChangeEvent>,
    ) -> Result<()> {
        let params = DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier { uri, version },
            content_changes,
        };
        self.notify("textDocument/didChange", Some(&params)).await
    }

    pub async fn did_save(&self, uri: Uri, text: Option<String>) -> Result<()> {
        let params = DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier { uri },
            text,
        };
        self.notify("textDocument/didSave", Some(&params)).await
    }

    pub async fn did_close(&self, uri: Uri) -> Result<()> {
        let params = DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier { uri },
        };
        self.notify("textDocument/didClose", Some(&params)).await
    }

    pub async fn hover(
        &self,
        uri: Uri,
        position: Position,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<Hover>> {
        let params = HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position,
            },
            work_done_progress_params: Default::default(),
        };
        self.request(
            "textDocument/hover",
            &params,
            DEFAULT_REQUEST_TIMEOUT,
            cancel,
        )
        .await
    }

    pub async fn definition(
        &self,
        uri: Uri,
        position: Position,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let params = GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        self.request(
            "textDocument/definition",
            &params,
            DEFAULT_REQUEST_TIMEOUT,
            cancel,
        )
        .await
    }

    pub async fn completion(
        &self,
        uri: Uri,
        position: Position,
        context: Option<CompletionContext>,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<CompletionResponse>> {
        let params = CompletionParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context,
        };
        self.request(
            "textDocument/completion",
            &params,
            DEFAULT_REQUEST_TIMEOUT,
            cancel,
        )
        .await
    }

    pub async fn code_action(
        &self,
        uri: Uri,
        range: Range,
        diagnostics: Vec<lsp_types::Diagnostic>,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<CodeActionResponse>> {
        let params = CodeActionParams {
            text_document: TextDocumentIdentifier { uri },
            range,
            context: CodeActionContext {
                diagnostics,
                ..Default::default()
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        self.request(
            "textDocument/codeAction",
            &params,
            DEFAULT_REQUEST_TIMEOUT,
            cancel,
        )
        .await
    }

    pub async fn document_symbol(
        &self,
        uri: Uri,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let params = DocumentSymbolParams {
            text_document: TextDocumentIdentifier { uri },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        self.request(
            "textDocument/documentSymbol",
            &params,
            DEFAULT_REQUEST_TIMEOUT,
            cancel,
        )
        .await
    }
}

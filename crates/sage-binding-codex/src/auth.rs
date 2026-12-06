use serde_json::{Map, Value, json};

use crate::{
    discovery::schema::{api_key_account, managed_chatgpt, valid_account_read},
    incoming::{IncomingEvent, IngressDisposition},
    state::CodexAdapter,
};
use sage_acp_core::transport::{Frame, OutboundFrame};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};
use sage_core::limits::LIMITS;

const AUTH_URL_BYTES: usize = 16_384;
const LOGIN_ID_BYTES: usize = 64;
const AUTH_ERROR_BYTES: usize = 8_192;

mod api_key;
mod browser;
mod notification;
mod router;
mod runner;
mod transport;
pub use api_key::NativeApiKey;
pub use browser::NativeBrowser;
pub use notification::{CodexAuthMode, CodexAuthNotification};
pub use runner::{
    AuthBrowser, AuthTransport, CodexAuthDeadline, CodexAuthOutcome, run_account_protocol,
    run_api_key_protocol, run_login_protocol, run_logout_protocol,
};
pub use transport::ProductionAuthTransport;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexAuthError {
    #[error("Codex authentication protocol failed")]
    Protocol,
    #[error("Codex authentication URL is outside policy")]
    UrlPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLoginId(String);

impl NativeLoginId {
    pub(super) fn parse(value: &str) -> Result<Self, CodexAuthError> {
        if value.is_empty()
            || value.len() > LOGIN_ID_BYTES
            || value.contains('\0')
            || uuid::Uuid::parse_str(value).is_err()
        {
            return Err(CodexAuthError::Protocol);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAuthUrl(String);

impl NativeAuthUrl {
    pub(super) fn parse(value: &str) -> Result<Self, CodexAuthError> {
        if value.is_empty() || value.len() > AUTH_URL_BYTES || value.contains(['\0', '\r', '\n']) {
            return Err(CodexAuthError::UrlPolicy);
        }
        let url = url::Url::parse(value).map_err(|_| CodexAuthError::UrlPolicy)?;
        if url.scheme() != "https"
            || url.host_str() != Some("auth.openai.com")
            || !matches!(url.port(), None | Some(443))
            || url.path() != "/oauth/authorize"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_none()
        {
            return Err(CodexAuthError::UrlPolicy);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct CodexAuthRequest {
    id: u64,
    frame: OutboundFrame,
}

impl CodexAuthRequest {
    pub fn id(&self) -> u64 {
        self.id
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn payload(&self) -> &[u8] {
        self.frame.payload()
    }

    pub fn into_frame(self) -> OutboundFrame {
        self.frame
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexAuthAccount {
    SignedOut,
    SignedIn,
}

pub struct CodexAuthProtocol {
    adapter: CodexAdapter,
    next_request_id: u64,
}

impl CodexAuthProtocol {
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(binding_digest: [u8; 32], runtime_epoch: RuntimeEpoch) -> Self {
        Self::with_adapter(CodexAdapter::for_test(
            binding_digest,
            runtime_epoch,
            SageAgentSessionId::parse(format!("session-codex-auth-{}", runtime_epoch.get()))
                .expect("bounded auth identity"),
        ))
    }

    pub fn from_admitted_binding(
        binding: &crate::AdmittedCodexBinding,
        runtime_epoch: RuntimeEpoch,
    ) -> Self {
        Self::with_adapter(CodexAdapter::from_admitted_binding(
            binding,
            runtime_epoch,
            SageAgentSessionId::parse(format!("session-codex-auth-{}", runtime_epoch.get()))
                .expect("bounded auth identity"),
        ))
    }

    fn with_adapter(adapter: CodexAdapter) -> Self {
        Self {
            adapter,
            next_request_id: 0,
        }
    }

    pub fn initialize_request(&mut self) -> Result<CodexAuthRequest, CodexAuthError> {
        let id = self.next_id()?;
        let request = self
            .adapter
            .initialize(id)
            .map_err(|_| CodexAuthError::Protocol)?;
        let frame = OutboundFrame::new(request.bytes).map_err(|_| CodexAuthError::Protocol)?;
        Ok(CodexAuthRequest { id, frame })
    }

    pub fn accept_initialize(
        &mut self,
        frame: &Frame,
        expected_id: u64,
    ) -> Result<OutboundFrame, CodexAuthError> {
        require_response_id(frame, expected_id)?;
        let disposition = self
            .adapter
            .ingest(frame.as_bytes(), &NoResources)
            .map_err(|_| CodexAuthError::Protocol)?;
        let IngressDisposition::Events(events) = disposition else {
            return Err(CodexAuthError::Protocol);
        };
        if !matches!(events.as_slice(), [IncomingEvent::Initialized { .. }]) {
            return Err(CodexAuthError::Protocol);
        }
        let bytes = self
            .adapter
            .initialized()
            .map_err(|_| CodexAuthError::Protocol)?;
        OutboundFrame::new(bytes).map_err(|_| CodexAuthError::Protocol)
    }

    pub fn account_request(&mut self) -> Result<CodexAuthRequest, CodexAuthError> {
        self.request("account/read", Some(json!({})))
    }

    pub fn accept_account(
        &self,
        frame: &Frame,
        expected_id: u64,
    ) -> Result<CodexAuthAccount, CodexAuthError> {
        let result = response_result(frame, expected_id)?;
        if !valid_account_read(&result) {
            return Err(CodexAuthError::Protocol);
        }
        match result.get("account") {
            Some(Value::Null) => Ok(CodexAuthAccount::SignedOut),
            Some(Value::Object(account))
                if api_key_account(account) || managed_chatgpt(account) =>
            {
                Ok(CodexAuthAccount::SignedIn)
            }
            _ => Err(CodexAuthError::Protocol),
        }
    }

    pub fn login_request(&mut self) -> Result<CodexAuthRequest, CodexAuthError> {
        self.request(
            "account/login/start",
            Some(json!({"type":"chatgpt","appBrand":null})),
        )
    }

    pub fn cancel_request(
        &mut self,
        login_id: &NativeLoginId,
    ) -> Result<CodexAuthRequest, CodexAuthError> {
        self.request(
            "account/login/cancel",
            Some(json!({"loginId":login_id.as_str()})),
        )
    }

    pub fn logout_request(&mut self) -> Result<CodexAuthRequest, CodexAuthError> {
        self.request("account/logout", None)
    }

    pub fn accept_login_started(
        &self,
        frame: &Frame,
        expected_id: u64,
    ) -> Result<(NativeLoginId, NativeAuthUrl), CodexAuthError> {
        let result = response_result(frame, expected_id)?;
        if result.len() != 3 || result.get("type").and_then(Value::as_str) != Some("chatgpt") {
            return Err(CodexAuthError::Protocol);
        }
        let login_id = result
            .get("loginId")
            .and_then(Value::as_str)
            .ok_or(CodexAuthError::Protocol)
            .and_then(NativeLoginId::parse)?;
        let auth_url = result
            .get("authUrl")
            .and_then(Value::as_str)
            .ok_or(CodexAuthError::Protocol)
            .and_then(NativeAuthUrl::parse)?;
        Ok((login_id, auth_url))
    }

    pub fn accept_empty_response(
        &self,
        frame: &Frame,
        expected_id: u64,
    ) -> Result<(), CodexAuthError> {
        if response_result(frame, expected_id)?.is_empty() {
            Ok(())
        } else {
            Err(CodexAuthError::Protocol)
        }
    }

    pub fn accept_cancel_response(
        &self,
        frame: &Frame,
        expected_id: u64,
    ) -> Result<bool, CodexAuthError> {
        let result = response_result(frame, expected_id)?;
        if result.len() != 1 {
            return Err(CodexAuthError::Protocol);
        }
        match result.get("status").and_then(Value::as_str) {
            Some("canceled") => Ok(true),
            Some("notFound") => Ok(false),
            _ => Err(CodexAuthError::Protocol),
        }
    }

    fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
    ) -> Result<CodexAuthRequest, CodexAuthError> {
        let id = self.next_id()?;
        let value = match params {
            Some(params) => json!({"id":id,"method":method,"params":params}),
            None => json!({"id":id,"method":method}),
        };
        let bytes = serde_json::to_vec(&value).map_err(|_| CodexAuthError::Protocol)?;
        if bytes.len() >= LIMITS.wire.frame_bytes as usize
            || bytes.iter().any(|byte| matches!(byte, b'\n' | b'\r'))
        {
            return Err(CodexAuthError::Protocol);
        }
        let frame = OutboundFrame::new(bytes).map_err(|_| CodexAuthError::Protocol)?;
        Ok(CodexAuthRequest { id, frame })
    }

    fn next_id(&mut self) -> Result<u64, CodexAuthError> {
        self.next_request_id = self
            .next_request_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .ok_or(CodexAuthError::Protocol)?;
        Ok(self.next_request_id)
    }
}

fn response_result(frame: &Frame, expected: u64) -> Result<Map<String, Value>, CodexAuthError> {
    let value: Value =
        serde_json::from_slice(frame.as_bytes()).map_err(|_| CodexAuthError::Protocol)?;
    crate::incoming::validate_shape(&value).map_err(|_| CodexAuthError::Protocol)?;
    let object = value.as_object().ok_or(CodexAuthError::Protocol)?;
    if object.len() != 2
        || object.get("id").and_then(Value::as_u64) != Some(expected)
        || object.contains_key("error")
        || object.contains_key("method")
    {
        return Err(CodexAuthError::Protocol);
    }
    object
        .get("result")
        .and_then(Value::as_object)
        .cloned()
        .ok_or(CodexAuthError::Protocol)
}

fn require_response_id(frame: &Frame, expected: u64) -> Result<(), CodexAuthError> {
    response_result(frame, expected).map(drop)
}

struct NoResources;

impl sage_acp_core::adapter::ResourceMapper for NoResources {
    fn map_existing(
        &self,
        _: &str,
    ) -> Result<
        sage_acp_protocol::intent::SafeResourceRef,
        sage_acp_protocol::intent::UnavailableResourceReason,
    > {
        Err(sage_acp_protocol::intent::UnavailableResourceReason::Unsupported)
    }
}

#[cfg(test)]
mod tests;

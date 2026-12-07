use std::sync::atomic::{AtomicBool, Ordering};

use sage_acp_core::runtime::RuntimeFactory;
use sage_binding_codex::CodexRuntimeFactory;

use super::*;

static TEST_FACTORY_CONSTRUCTED: AtomicBool = AtomicBool::new(false);
static TEST_TURN_DISPATCHED: AtomicBool = AtomicBool::new(false);
static TEST_CANCEL_DISPATCHED: AtomicBool = AtomicBool::new(false);
static TEST_CLOSE_DISPATCHED: AtomicBool = AtomicBool::new(false);

pub const TEST_BINDING_ID: &str = "registry-test-app-server";

pub fn take_test_factory_construction_for_test() -> bool {
    TEST_FACTORY_CONSTRUCTED.swap(false, Ordering::AcqRel)
}
pub fn take_test_turn_dispatch_for_test() -> bool {
    TEST_TURN_DISPATCHED.swap(false, Ordering::AcqRel)
}
pub fn take_test_cancel_dispatch_for_test() -> bool {
    TEST_CANCEL_DISPATCHED.swap(false, Ordering::AcqRel)
}
pub fn take_test_close_dispatch_for_test() -> bool {
    TEST_CLOSE_DISPATCHED.swap(false, Ordering::AcqRel)
}

pub(super) fn launch_factory(
    binding: AdmittedBinding,
    root: BindingProjectRoot,
    _mcp: sage_acp_core::mcp::McpAdmission,
) -> Box<dyn RuntimeFactory> {
    let (AdmittedBinding::Codex(binding), BindingProjectRoot::Codex(root)) = (binding, root) else {
        unreachable!("test binding uses Codex authority")
    };
    Box::new(TestRuntimeFactory(
        CodexRuntimeFactory::from_admitted_binding(binding, root),
    ))
}

pub(super) fn turn_dispatch(
    _: &crate::service::AcpService,
    _: sage_acp_runtime::HostPromptIntent,
) -> Result<
    sage_acp_runtime::HostOutcome,
    sage_acp_core::prompt_send::PromptSendError<crate::service::CodexSessionError>,
> {
    TEST_TURN_DISPATCHED.store(true, Ordering::Release);
    Err(sage_acp_core::prompt_send::PromptSendError::unknown(
        crate::service::CodexSessionError::Intent,
    ))
}

pub(super) fn cancel_dispatch(
    _: &crate::service::AcpService,
    _: sage_acp_runtime::HostCancelIntent,
) -> Result<sage_acp_runtime::HostOutcome, crate::service::CodexSessionError> {
    TEST_CANCEL_DISPATCHED.store(true, Ordering::Release);
    Err(crate::service::CodexSessionError::Intent)
}

pub(super) fn close_dispatch(
    _: &crate::service::AcpService,
    _: sage_acp_store::store::CloseSessionCommand,
) -> Result<sage_acp_runtime::HostOutcome, crate::service::CodexSessionError> {
    TEST_CLOSE_DISPATCHED.store(true, Ordering::Release);
    Err(crate::service::CodexSessionError::Intent)
}

struct TestRuntimeFactory(CodexRuntimeFactory);

impl RuntimeFactory for TestRuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: sage_acp_protocol::contract::RuntimeEpoch,
        session_id: sage_acp_protocol::contract::SageAgentSessionId,
    ) -> Result<sage_acp_core::runtime::NativeRuntime, sage_acp_core::adapter::AdapterRuntimeError>
    {
        TEST_FACTORY_CONSTRUCTED.store(true, Ordering::Release);
        Box::new(self.0).construct(runtime_epoch, session_id)
    }
}

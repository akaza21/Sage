#[cfg(feature = "fixture")]
mod bridge_fixture;
mod fork_tests;
mod pump_contract;
#[cfg(feature = "fixture")]
mod title_retry;
mod wire_replay_tests;

use sage_acp_core::{
    adapter::{AdapterCommand, AdapterEvent, AdapterRuntimeError, HarnessAdapter},
    prompt::Prompt,
    transport::IncrementalFrameDecoder,
};
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::{ExternalId, NormalizedPayload},
};
use sage_binding_pi::{PiRuntime, test_support::*};
use serde_json::{Value, json};

#[cfg(feature = "acp-fixture")]
mod bridge_fixture;
#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
mod fixture_tests;
mod fork_tests;
mod pump_contract;
#[cfg(feature = "acp-fixture")]
mod title_retry;
mod wire_replay_tests;

use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError,
        EgressResolution, EgressToken, HarnessAdapter, ResourceMapper,
    },
    prompt::Prompt,
    transport::{Frame, IncrementalFrameDecoder},
};
use sage_acp_protocol::{
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageServerRequestId},
    intent::{CapabilitySnapshotV1, ExternalId, NormalizedPayload},
};
use sage_binding_pi::{PiRuntime, test_support::*};
use serde_json::{Value, json};

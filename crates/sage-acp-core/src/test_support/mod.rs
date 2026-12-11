pub mod factories;
mod intercepting_adapter;
mod scripted_adapter;

pub use factories::{
    capabilities_json_with, capabilities_with, default_capabilities, idle_intent_snapshot,
    test_owner,
};
pub use intercepting_adapter::InterceptingAdapter;
pub use scripted_adapter::ScriptedAdapter;

use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, SageRootId},
    intent::{SafeResourceRef, UnavailableResourceReason},
};

use serde_json::Value;

use crate::{
    adapter::{AdapterCommand, ResourceMapper},
    prompt::Prompt,
    transport::{Frame, IncrementalFrameDecoder},
};

pub fn json_frame(value: &Value) -> Frame {
    let mut bytes = serde_json::to_vec(value).expect("json");
    bytes.push(b'\n');
    let mut decoder = IncrementalFrameDecoder::new();
    let mut frame = None;
    for chunk in bytes.chunks(8_192) {
        let next = decoder.push_chunk(chunk).expect("valid frame");
        assert!(frame.is_none());
        frame = next.or(frame);
    }
    frame.expect("complete frame")
}

pub fn prompt_command(
    text: impl AsRef<str>,
    client_message_id: impl AsRef<str>,
    access_mode: SessionAccessMode,
) -> AdapterCommand {
    prompt_command_with(
        Prompt::new("prompt", text.as_ref()).expect("test prompt"),
        client_message_id,
        access_mode,
    )
}

pub fn prompt_command_with(
    prompt: Prompt,
    client_message_id: impl AsRef<str>,
    access_mode: SessionAccessMode,
) -> AdapterCommand {
    AdapterCommand::Prompt {
        prompt,
        client_message_id: RequiredText::new("client", client_message_id.as_ref())
            .expect("test client message id"),
        access_mode,
    }
}

pub use crate::adapter::NoResources;
pub use crate::adapter::NoResources as ForeignResources;

#[derive(Debug, Clone, Copy, Default)]
pub struct UnsupportedResources;

impl ResourceMapper for UnsupportedResources {
    fn map_existing(&self, _: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Unsupported)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MissingResources;

impl ResourceMapper for MissingResources {
    fn map_existing(&self, _: &str) -> Result<SafeResourceRef, UnavailableResourceReason> {
        Err(UnavailableResourceReason::Missing)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FixedMapper {
    pub native_path: &'static str,
    pub root_id: &'static str,
    pub relative_path: &'static str,
}

impl FixedMapper {
    pub const fn new(
        native_path: &'static str,
        root_id: &'static str,
        relative_path: &'static str,
    ) -> Self {
        Self {
            native_path,
            root_id,
            relative_path,
        }
    }
}

impl ResourceMapper for FixedMapper {
    fn map_existing(
        &self,
        absolute_path: &str,
    ) -> Result<SafeResourceRef, UnavailableResourceReason> {
        if absolute_path != self.native_path {
            return Err(UnavailableResourceReason::Foreign);
        }
        Ok(SafeResourceRef::new(
            SageRootId::parse(self.root_id).expect("test root id"),
            self.relative_path,
        )
        .expect("test resource"))
    }
}

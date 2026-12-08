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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_mapper_maps_only_its_native_path() {
        let mapper = FixedMapper::new(r"C:\repo\src\lib.rs", "root-one", "src/lib.rs");
        let mapped = mapper.map_existing(r"C:\repo\src\lib.rs").expect("mapped");
        assert_eq!(mapped.root_id.as_str(), "root-one");
        assert_eq!(mapped.relative_path.as_str(), "src/lib.rs");
        assert_eq!(
            mapper.map_existing(r"C:\elsewhere\lib.rs").err(),
            Some(UnavailableResourceReason::Foreign)
        );
        assert_eq!(
            ForeignResources.map_existing("x").err(),
            Some(UnavailableResourceReason::Foreign)
        );
        assert_eq!(
            UnsupportedResources.map_existing("x").err(),
            Some(UnavailableResourceReason::Unsupported)
        );
        assert_eq!(
            MissingResources.map_existing("x").err(),
            Some(UnavailableResourceReason::Missing)
        );
    }

    #[test]
    fn json_frame_round_trips_one_newline_delimited_value() {
        let value = serde_json::json!({"jsonrpc": "2.0", "id": 7, "result": {}});
        let frame = json_frame(&value);
        let decoded: Value = serde_json::from_slice(frame.as_bytes()).expect("payload json");
        assert_eq!(decoded, value);
    }

    #[test]
    fn prompt_command_carries_text_id_and_access_mode() {
        let AdapterCommand::Prompt {
            prompt,
            client_message_id,
            access_mode,
        } = prompt_command("hello", "client-1", SessionAccessMode::Ask)
        else {
            panic!("prompt command");
        };
        assert_eq!(prompt.text.as_str(), "hello");
        assert_eq!(client_message_id.as_str(), "client-1");
        assert_eq!(access_mode, SessionAccessMode::Ask);
    }
}

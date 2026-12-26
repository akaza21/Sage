use super::*;
use crate::{
    AdapterOutput,
    decode::{self, Record},
};
use sage_acp_core::{MessageFields, OrAdapterError};

impl PiRuntime {
    pub(super) fn ingest_frame(
        &mut self,
        frame: &Frame,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.poisoned {
            return Err(AdapterRuntimeError::Operation);
        }
        let record = decode::decode_record_with_optional_request(frame.as_bytes(), |command| {
            self.optional_request(command)
        });
        if let Ok(Record::Event { kind, value }) = &record
            && kind == "extension_ui_request"
        {
            let ours = |text: &&str| text.starts_with("sage.pi.");
            if value.text("method") == Some("setStatus")
                && let Some(key) = value.text("statusKey").filter(ours)
            {
                return self.bridge_status(key, value);
            }
            if value.text("title").filter(ours).is_some() {
                return self.ingest_bridge(value, frame);
            }
        }
        let request_digest = request_payload_digest(frame).or_frame()?;
        self.ingest_decoded_record(record, request_digest, resources)
    }

    pub(super) fn ingest_dense_value(
        &mut self,
        value: serde_json::Value,
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.poisoned {
            return Err(AdapterRuntimeError::Operation);
        }
        let request_digest = sage_acp_core::request_value_digest(&value);
        let record = decode::decode_value_with_optional_request(value, |command| {
            self.optional_request(command)
        });
        self.ingest_decoded_record(record, request_digest, resources)
    }

    fn optional_request(&self, command: &str) -> Option<&str> {
        let id = self
            .translator
            .sole_optional_discovery_request_id(command)?;
        (command != "get_available_thinking_levels" || self.is_thinking_request(id)).then_some(id)
    }

    fn is_thinking_request(&self, id: &str) -> bool {
        self.thinking_request
            .as_ref()
            .is_some_and(|asked| asked.command_id == id)
    }

    fn ingest_decoded_record(
        &mut self,
        record: Result<Record, AdapterError>,
        request_digest: [u8; 32],
        resources: &dyn ResourceMapper,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let thinking_reply = matches!(&record, Ok(Record::Response(response))
            if self.is_thinking_request(&response.id) && response.command == "get_available_thinking_levels");
        if matches!(&record, Ok(Record::Response(response))
            if !response.success && response.command == "get_commands" && self.translator.sole_optional_discovery_request_id("get_commands") == Some(response.id.as_str()))
        {
            self.commands_pending = false;
        }
        let artifact_stream_event = self.extract_artifact_stream_event(&record);
        let outputs = match record.and_then(|record| self.ingest_record(record)) {
            Ok(outputs) => outputs,
            Err(error) => {
                if matches!(error, AdapterError::ConfigMutationRejected) {
                    return Err(error.into());
                }
                if self.refresh_thinking_after_model {
                    self.current_thinking = None;
                    self.available_thinking.clear();
                }
                if thinking_reply {
                    let stale = !self.take_thinking_request();
                    return self.thinking_failed(stale);
                }
                if self.staged_initialize.take().is_some() {
                    self.poisoned = true;
                }
                return Err(error.into());
            }
        };
        let has = |wanted: fn(&AdapterOutput) -> bool| outputs.iter().any(wanted);
        let failed = has(|output| matches!(output, AdapterOutput::Error { .. }));
        let state = has(|output| matches!(output, AdapterOutput::State(_)));
        let models = has(|output| matches!(output, AdapterOutput::Models(_)));
        if thinking_reply && has(|output| matches!(output, AdapterOutput::LateIgnored)) {
            self.thinking_request = None;
        }
        if self.staged_initialize.is_some() && models {
            self.staged_initialize = None;
            self.poisoned = true;
            return Err(AdapterRuntimeError::Frame);
        }
        self.apply_artifact_stream_event(artifact_stream_event, &outputs);
        let advance = self.staged_initialize.is_some() && state;
        if failed && self.refresh_thinking_after_model {
            self.current_thinking = None;
            self.available_thinking.clear();
        }
        if thinking_reply && failed {
            self.thinking_request = None;
            return self.thinking_failed(false);
        }
        if failed {
            self.staged_initialize = None;
        }
        let staged = if advance {
            self.require_bridge_ready()?;
            let outbound = self.staged_initialize.take().or_operation()?;
            Some(self.reserve(outbound)?)
        } else {
            None
        };
        self.translate_outputs(outputs, staged, request_digest, resources)
    }

    fn thinking_failed(&mut self, stale: bool) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.refresh_thinking_after_model = false;
        self.thinking_hydration_failed = !stale;
        self.available_thinking.clear();
        let event = if stale || self.active_turn.is_some() {
            AdapterEvent::IgnoredLate
        } else {
            AdapterEvent::IgnoredDuplicate
        };
        AdapterBatch::new(vec![event], Vec::new())
    }
}

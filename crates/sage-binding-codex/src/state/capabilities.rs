use serde_json::{Map, Value};

use sage_acp_core::MessageFields;
use sage_acp_protocol::intent::CapabilitySnapshotV1;

use super::{AdapterError, CodexAdapter};

const USER_AGENT_BYTES_MAX: usize = 1024;
const PRODUCT_TOKEN_BYTES_MAX: usize = 64;

impl CodexAdapter {
    pub fn accept_initialize(
        &mut self,
        result: &Map<String, Value>,
    ) -> Result<CapabilitySnapshotV1, AdapterError> {
        if !valid_initialize_result(result, &self.build.version) {
            if crate::incoming::reports_diagnostics() {
                tracing::warn!(
                    runtime_version = self.build.version,
                    result_fields = ?result.keys().collect::<Vec<_>>(),
                    user_agent = ?result.get("userAgent"),
                    codex_home = ?result.get("codexHome"),
                    platform_family = ?result.get("platformFamily"),
                    platform_os = ?result.get("platformOs"),
                    "Codex discovery initialize identity validation failed"
                );
            }
            return Err(AdapterError::CapabilityUnavailable);
        }

        let snapshot = self.build.capabilities()?;
        self.negotiated = Some(snapshot.clone());
        self.list_commands(Vec::new());
        Ok(snapshot)
    }
}

pub(crate) fn valid_initialize_result(result: &Map<String, Value>, runtime_version: &str) -> bool {
    (result.text("userAgent")).is_some_and(|agent| valid_user_agent(agent, runtime_version))
        && (result.text("codexHome")).is_some_and(valid_observed_codex_home)
}

fn valid_observed_codex_home(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32 * 1024
        && !value.chars().any(char::is_control)
        && (value.starts_with('/')
            || value.as_bytes().get(0..3).is_some_and(|prefix| {
                prefix[0].is_ascii_alphabetic()
                    && prefix[1] == b':'
                    && matches!(prefix[2], b'\\' | b'/')
            }))
}

fn valid_user_agent(value: &str, runtime_version: &str) -> bool {
    if value.len() > USER_AGENT_BYTES_MAX || value.chars().any(char::is_control) {
        return false;
    }
    let version = runtime_version.split_ascii_whitespace().next_back();
    let Some((version, (product, rest))) = version.zip(value.split_once('/')) else {
        return false;
    };
    valid_product_token(product)
        && (rest.strip_prefix(version))
            .is_some_and(|details| details.is_empty() || details.starts_with(' '))
}

fn valid_product_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= PRODUCT_TOKEN_BYTES_MAX
        && !value.starts_with(' ')
        && !value.ends_with(' ')
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'.' | b'-' | b'_' | b'+')
        })
}

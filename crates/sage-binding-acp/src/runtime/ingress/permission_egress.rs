use serde_json::{Value, json};

use sage_acp_core::{AdapterRuntimeError, MessageFields, OrAdapterError};
use sage_acp_protocol::intent::ExternalId;

use super::super::{PermissionReply, outbound};

pub(super) fn offered_option_id(value: &Value, wanted: &str) -> Option<String> {
    value
        .pointer("/params/options")?
        .as_array()?
        .iter()
        .take(8)
        .find_map(|option| {
            let matching = option["kind"] == wanted
                || (option["kind"].as_str().is_none_or(str::is_empty)
                    && match wanted {
                        "allow_once" => {
                            matches!(option["name"].as_str(), Some("Allow" | "Allow once"))
                        }
                        "allow_always" => option["name"].as_str() == Some("Allow always"),
                        _ => false,
                    });
            matching.then_some(())?;
            option
                .text("optionId")
                .filter(|id| !id.is_empty() && id.len() <= 64)
        })
        .map(str::to_owned)
}

pub(in super::super) fn permission_egress(
    request_id: &ExternalId,
    wire_id: &Value,
    reply: PermissionReply,
    replay: bool,
    selected_option_id: Option<&str>,
) -> Result<sage_acp_core::AdapterEgress, AdapterRuntimeError> {
    let (outcome, token) = match reply {
        PermissionReply::Deny => (
            match selected_option_id {
                Some(id) => json!({"outcome":"selected","optionId":id}),
                None => json!({"outcome":"cancelled"}),
            },
            sage_acp_core::EgressToken::mandatory_deny(request_id.clone(), replay),
        ),
        PermissionReply::AllowOnce | PermissionReply::AllowAlways => (
            json!({"outcome":"selected","optionId":selected_option_id.or_teardown()?}),
            sage_acp_core::EgressToken::permission_allow(request_id.clone()),
        ),
        PermissionReply::AwaitUser => return Err(AdapterRuntimeError::EgressIntent),
    };
    Ok(sage_acp_core::AdapterEgress::new(
        outbound(json!({"jsonrpc":"2.0","id":wire_id,"result":{"outcome":outcome}}))?,
        token,
    ))
}

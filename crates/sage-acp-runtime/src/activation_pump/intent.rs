use sage_acp_protocol::contract::RuntimeEpoch;
use sage_core::limits::LIMITS;

use super::{ActivationIntent, ActivationMode};

pub(super) fn valid_intent(intent: &ActivationIntent) -> bool {
    let root = match &intent.mode {
        ActivationMode::New { native_root, .. } | ActivationMode::Resume { native_root, .. } => {
            Some(native_root)
        }
        ActivationMode::Load { .. } => None,
    };
    intent.binding_digest != [0; 32]
        && intent.owner.runtime_epoch != RuntimeEpoch::ZERO
        && valid_digest(&intent.artifact_digest)
        && root.is_none_or(|root| {
            !root.is_empty()
                && root.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
                && !root.as_bytes().contains(&0)
        })
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

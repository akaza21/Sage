use sage_acp_core::ActivityRole;
use sage_acp_protocol::lifecycle::{
    ActivityLifecycle, DeliveryState, ItemLifecycle, Residency, ServerRequestState, SessionState,
    ToolState, TurnState,
};

use super::StoreError;

pub trait StoredName: Sized {
    fn stored(text: &str) -> Result<Self, StoreError>;
}

macro_rules! stored_names {
    ($($name:ident: $label:literal,)+) => {
        $(impl StoredName for $name {
            fn stored(text: &str) -> Result<Self, StoreError> {
                Self::parse(text).ok_or(StoreError::Corrupt($label))
            }
        })+
    };
}

stored_names! {
    ActivityLifecycle: "unknown lifecycle state",
    ActivityRole: "activity role",
    DeliveryState: "delivery state",
    ItemLifecycle: "unknown lifecycle state",
    Residency: "residency",
    ServerRequestState: "unknown lifecycle state",
    SessionState: "unknown lifecycle state",
    ToolState: "unknown lifecycle state",
    TurnState: "turn state",
}

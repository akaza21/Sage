use serde_json::Value;

use super::{AdapterError, CodexAdapter, RequestKind};
use crate::request::OutgoingRequest;

fn is_rate_limits(kind: RequestKind) -> bool {
    kind == RequestKind::RateLimitsRead
}

impl CodexAdapter {
    pub(crate) fn rate_limits_read(&mut self, id: u64) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|_| true)?;
        let unanswered = self.abandoned(is_rate_limits) > 0;
        if self.rate_limits_read_pending()
            || (self.rate_limits_blocked && unanswered)
            || self.abandoned_too_many(is_rate_limits)
        {
            return Err(AdapterError::TurnIntentConflict);
        }
        self.reserve(OutgoingRequest::build(
            id,
            RequestKind::RateLimitsRead,
            Value::Null,
        )?)
    }

    pub(crate) fn rate_limits_read_pending(&self) -> bool {
        self.awaits(RequestKind::RateLimitsRead)
    }

    pub(crate) fn abandon_rate_limits_read(&mut self) {
        self.rate_limits_blocked |= self.abandon(is_rate_limits);
    }

    pub(crate) fn rate_limits_pushed(&mut self) {
        self.rate_limits_blocked = false;
    }
}

use std::collections::VecDeque;

use serde_json::Value;

use sage_acp_core::Frame;

use super::{CodexAuthError, CodexAuthNotification, CodexAuthProtocol};

const ROUTER_FRAMES: usize = 4;
const ROUTER_BYTES: usize = 20 * 1024;

pub(super) enum RoutedFrame {
    Response { id: u64, frame: Frame },
    Notification,
}

pub(super) struct AuthFrameRouter {
    notifications: VecDeque<(usize, CodexAuthNotification)>,
    retained_bytes: usize,
}

impl AuthFrameRouter {
    pub(super) fn new() -> Self {
        Self {
            notifications: VecDeque::new(),
            retained_bytes: 0,
        }
    }

    pub(super) fn route(
        &mut self,
        protocol: &CodexAuthProtocol,
        frame: Frame,
    ) -> Result<RoutedFrame, CodexAuthError> {
        let value: Value =
            serde_json::from_slice(frame.as_bytes()).map_err(|_| CodexAuthError::Protocol)?;
        let object = value.as_object().ok_or(CodexAuthError::Protocol)?;
        if let Some(id) = object.get("id").and_then(Value::as_u64) {
            return Ok(RoutedFrame::Response { id, frame });
        }
        let notification = protocol.accept_notification(&frame)?;
        let bytes = frame.len();
        let retained = self
            .retained_bytes
            .checked_add(bytes)
            .filter(|retained| *retained <= ROUTER_BYTES)
            .ok_or(CodexAuthError::Protocol)?;
        if self.notifications.len() >= ROUTER_FRAMES {
            return Err(CodexAuthError::Protocol);
        }
        self.notifications.push_back((bytes, notification));
        self.retained_bytes = retained;
        Ok(RoutedFrame::Notification)
    }

    pub(super) fn pop_notification(&mut self) -> Option<CodexAuthNotification> {
        let (bytes, notification) = self.notifications.pop_front()?;
        self.retained_bytes = self.retained_bytes.saturating_sub(bytes);
        Some(notification)
    }
}

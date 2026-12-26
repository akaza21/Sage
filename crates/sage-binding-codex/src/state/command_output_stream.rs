use std::fmt;

use crate::incoming::command_output_token;
use sage_acp_protocol::command_output::{RetainedCommandOutput, retain_command_output};
use sage_core::limits::LIMITS;

const REDACTED: &str = "[redacted]";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CommandOutputStream {
    shown: RetainedCommandOutput,
    pending: String,
    redact_next: bool,
    discarding_token: bool,
}

impl fmt::Debug for CommandOutputStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommandOutputStream")
            .field("shown_bytes", &self.shown.text.len())
            .field("pending_bytes", &self.pending.len())
            .field("truncated", &self.shown.truncated)
            .finish_non_exhaustive()
    }
}

impl Default for CommandOutputStream {
    fn default() -> Self {
        Self {
            shown: RetainedCommandOutput {
                text: String::new(),
                truncated: false,
            },
            pending: String::new(),
            redact_next: false,
            discarding_token: false,
        }
    }
}

impl CommandOutputStream {
    pub(crate) fn append(&mut self, delta: &str) {
        for part in delta.split_inclusive(char::is_whitespace) {
            let token = part.trim_end();
            self.append_pending(token);
            if token.len() < part.len() {
                self.finish_token();
                self.shown.text.push_str(&part[token.len()..]);
            }
        }
        self.keep_tail();
    }

    pub(crate) fn finish(&mut self) {
        self.finish_token();
        self.keep_tail();
    }

    pub(crate) fn replace(&mut self, aggregate: &str) {
        *self = Self::default();
        self.append(aggregate);
    }

    pub(crate) fn render(&self) -> Option<String> {
        self.shown.display_text()
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.shown.text.len() + self.pending.len()
    }

    fn append_pending(&mut self, token: &str) {
        if self.discarding_token {
            return;
        }
        if self.pending.len() + token.len() > LIMITS.wire.retained_tool_output_bytes as usize {
            self.pending = String::new();
            self.discarding_token = true;
            self.shown.truncated = true;
            self.shown.text.push_str(REDACTED);
        } else {
            self.pending.push_str(token);
        }
    }

    fn finish_token(&mut self) {
        if std::mem::take(&mut self.discarding_token) {
            self.redact_next = false;
        } else if !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            let (shown, redact_next) = command_output_token(&pending, self.redact_next);
            self.shown.text.push_str(shown);
            self.redact_next = redact_next;
        }
    }

    fn keep_tail(&mut self) {
        if let Some(kept) = retain_command_output(&self.shown.text) {
            self.shown.text = kept.text;
            self.shown.truncated |= kept.truncated;
        }
    }
}

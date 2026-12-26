use sage_acp_protocol::intent::session_event::SessionScopedEvent;

use super::{CodexAdapter, push_bounded};

const PENDING_NOTICES_MAX: usize = 4;
const REPEATED_WARNINGS_MAX: usize = 4;
const BROWSER_FAILURES_MAX: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WarningKind {
    Config,
    Generic,
}

impl CodexAdapter {
    pub(crate) fn note_warning(&mut self, kind: WarningKind, text: &str) -> bool {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let text = lines.collect::<Vec<_>>().join("\n");
        let repeated =
            (self.recent_warnings.iter()).any(|(seen, shown)| *seen != kind && *shown == text);
        if !repeated {
            push_bounded(
                &mut self.recent_warnings,
                REPEATED_WARNINGS_MAX,
                (kind, text),
            );
        }
        !repeated
    }

    pub(crate) fn buffer_session_notice(&mut self, notice: SessionScopedEvent) {
        push_bounded(
            &mut self.pending_session_notices,
            PENDING_NOTICES_MAX,
            notice,
        );
    }

    pub(crate) fn take_session_notices(&mut self) -> Vec<SessionScopedEvent> {
        std::mem::take(&mut self.pending_session_notices)
    }

    pub(crate) fn mark_browser_mcp_failure_reported(&mut self) -> bool {
        !std::mem::replace(&mut self.browser_mcp_failure_reported, true)
    }

    pub(crate) fn buffer_browser_mcp_failure(&mut self, thread: &str) {
        let waiting = &mut self.pending_browser_mcp_failure_threads;
        if !self.browser_mcp_failure_reported && !waiting.iter().any(|known| known == thread) {
            push_bounded(waiting, BROWSER_FAILURES_MAX, thread.to_owned());
        }
    }

    pub(crate) fn take_browser_mcp_failure_for_thread(&mut self, thread: &str) -> bool {
        let waiting = std::mem::take(&mut self.pending_browser_mcp_failure_threads);
        waiting.iter().any(|known| known == thread) && self.mark_browser_mcp_failure_reported()
    }
}

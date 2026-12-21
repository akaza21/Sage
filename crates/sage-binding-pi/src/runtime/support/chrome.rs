use sage_acp_core::{AdapterBatch, AdapterEvent, AdapterRuntimeError};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::session_event::{SessionNotice, SessionNoticeLevel, SessionScopedEvent},
};

use super::super::PiRuntime;
use crate::chrome::ChromeUpdate;

impl PiRuntime {
    pub(super) fn chrome_update(
        &mut self,
        update: ChromeUpdate,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        match self.chrome.apply(update) {
            Some(note) => self.diagnostic_notice(
                SessionNoticeLevel::Info,
                "Pi extension",
                note.text(),
                Some(note.identity()),
            ),
            None => Ok(AdapterEvent::Absorbed),
        }
    }

    pub(super) fn chrome_snapshot(&mut self) -> Option<AdapterEvent> {
        self.external_session.as_ref()?;
        let chrome = self.chrome.take_snapshot(self.translator.question_now())?;
        Some(self.session_event(SessionScopedEvent::Chrome(chrome)))
    }

    pub(in crate::runtime) fn next_deadline(&self) -> Option<std::time::Instant> {
        let chrome = self
            .external_session
            .as_ref()
            .and_then(|_| self.chrome.deadline());
        self.next_question_deadline()
            .into_iter()
            .chain(chrome)
            .chain(self.pending_agents.next_deadline())
            .min()
    }

    pub(in crate::runtime) fn poll_deadlines(
        &mut self,
    ) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        let expired = self.expire_queued_questions()?;
        let active_turn = self.active_turn.as_ref();
        let agent_replies = self
            .pending_agents
            .drain_ready(|tcid| active_turn.is_some_and(|t| t.tools.contains_key(tcid)))?;
        let chrome = self.chrome_snapshot();
        if expired.is_none() && chrome.is_none() && agent_replies.is_empty() {
            return Ok(None);
        }
        let (mut events, mut egress) = expired.map(AdapterBatch::into_parts).unwrap_or_default();
        if let Some(chrome) = chrome {
            events.push(chrome);
        }
        egress.extend(agent_replies);
        AdapterBatch::new(events, egress).map(Some)
    }

    pub(super) fn notice(
        &self,
        level: SessionNoticeLevel,
        source: &str,
        message: &str,
        identity: Option<&str>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.notice_with_diagnostic(level, source, message, identity, false)
    }

    pub(super) fn diagnostic_notice(
        &self,
        level: SessionNoticeLevel,
        source: &str,
        message: &str,
        identity: Option<&str>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.notice_with_diagnostic(level, source, message, identity, true)
    }

    fn notice_with_diagnostic(
        &self,
        level: SessionNoticeLevel,
        source: &str,
        message: &str,
        identity: Option<&str>,
        diagnostic: bool,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        Ok(
            self.session_event(SessionScopedEvent::Notice(SessionNotice {
                usage_limit: None,
                identity: identity
                    .map(|identity| text("noticeIdentity", identity))
                    .transpose()?,
                level,
                diagnostic,
                text: text("noticeText", message)?,
                source: Some(text("noticeSource", source)?),
            })),
        )
    }
}

fn text<const MAX: usize>(
    field: &'static str,
    value: &str,
) -> Result<RequiredText<MAX>, AdapterRuntimeError> {
    RequiredText::new(field, value).map_err(|_| AdapterRuntimeError::Frame)
}

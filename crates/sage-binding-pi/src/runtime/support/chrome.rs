use sage_acp_core::{AdapterBatch, AdapterEvent, AdapterRuntimeError, OrAdapterError};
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
            Some(note) => self.notice(
                SessionNoticeLevel::Info,
                "Pi extension",
                note.text(),
                Some(note.identity()),
                true,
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
        text: &str,
        identity: Option<&str>,
        diagnostic: bool,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let identity = identity.map(|identity| RequiredText::new("noticeIdentity", identity));
        let notice = SessionNotice {
            usage_limit: None,
            identity: identity.transpose().or_frame()?,
            level,
            diagnostic,
            text: RequiredText::new("noticeText", text).or_frame()?,
            source: Some(RequiredText::new("noticeSource", source).or_frame()?),
        };
        Ok(self.session_event(SessionScopedEvent::Notice(notice)))
    }
}

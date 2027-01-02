//! ACP chat page reads, incremental measured refreshes (`#1410`), prompt dispatch,
//! and send cancellation.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::{AcpChatPage, MeasuredChatPage, PageSizeCache, TurnPageCursor};
use sage_core::error::AppResult;
use sage_host_protocol::event::HostEvent;

use crate::acp_session::invalid_request as invalid;
use crate::engine_state_types::TrackedSend;
use crate::local_engine::LocalHostEngine;

pub use crate::engine_dto_types::{ChatTurn, SaveFirst, SendPromptRequest, SteerTurnRequest};

pub(crate) struct RawMeasuredChatPage {
    pub(crate) measured: MeasuredChatPage,
    pub(crate) raw_turn_count: usize,
    pub(crate) raw_session_count: usize,
}

impl RawMeasuredChatPage {
    /// Restores the page back to its exact pre-`finish_loaded_page` store shape
    /// (clearing enriched `turns[0].access_mode` and dropping appended inherited fork turns)
    /// so `history_refresh` can reuse 100% of unaffected settled turns without cloning (`#1410`).
    pub(crate) fn into_raw_predecessor(mut self) -> MeasuredChatPage {
        if self.measured.page.turns.as_slice().len() > self.raw_turn_count {
            let own: Vec<_> = self
                .measured
                .page
                .turns
                .as_slice()
                .iter()
                .take(self.raw_turn_count)
                .cloned()
                .collect();
            if let Ok(bounded) = sage_acp_protocol::contract::BoundedVec::new("turns", own) {
                self.measured.page.turns = bounded;
            }
        }
        if self.measured.page.sessions.as_slice().len() > self.raw_session_count {
            let own: Vec<_> = self
                .measured
                .page
                .sessions
                .as_slice()
                .iter()
                .take(self.raw_session_count)
                .cloned()
                .collect();
            if let Ok(bounded) = sage_acp_protocol::contract::BoundedVec::new("sessions", own) {
                self.measured.page.sessions = bounded;
            }
        }
        if let Some(latest) = self.measured.page.turns.as_mut_slice().first_mut() {
            latest.access_mode = None;
        }
        self.measured
    }
}

pub fn diff_line(
    change: similar::Change<&str>,
    is_numbered: bool,
) -> sage_domain::editor::DiffLine {
    let number = |index: Option<usize>| {
        let line = index.filter(|_| is_numbered)?.saturating_add(1);
        Some(u32::try_from(line).unwrap_or(u32::MAX))
    };
    sage_domain::editor::DiffLine {
        kind: match change.tag() {
            similar::ChangeTag::Equal => "context",
            similar::ChangeTag::Insert => "added",
            similar::ChangeTag::Delete => "removed",
        }
        .to_owned(),
        old_line: number(change.old_index()),
        new_line: number(change.new_index()),
        text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
    }
}

impl LocalHostEngine {
    pub fn synced_acp_project_id(&self) -> Option<String> {
        self.inner
            .last_acp_project_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn load_chat_page(&self, project_id: &str, chat_id: &str) -> AppResult<AcpChatPage> {
        self.load_chat_page_with_cursor(project_id, chat_id, None)
    }

    pub fn set_chat_page_load_delay(&self, delay: Option<std::time::Duration>) {
        let ms = delay.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        self.inner
            .chat_page_load_delay_ms
            .store(ms, Ordering::Relaxed);
    }

    pub fn chat_page_load_delay(&self) -> Option<std::time::Duration> {
        let ms = self.inner.chat_page_load_delay_ms.load(Ordering::Relaxed);
        (ms > 0).then(|| std::time::Duration::from_millis(ms))
    }

    pub fn load_chat_page_with_cursor(
        &self,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
    ) -> AppResult<AcpChatPage> {
        self.load_chat_page_measured_with_cursor(project_id, chat_id, cursor)
            .map(|measured| measured.page)
    }

    pub fn load_chat_page_measured_with_cursor(
        &self,
        project_id: &str,
        chat_id: &str,
        cursor: Option<TurnPageCursor>,
    ) -> AppResult<MeasuredChatPage> {
        let project = SageProjectId::parse(project_id).map_err(invalid)?;
        let chat = SageChatId::parse(chat_id).map_err(invalid)?;
        let mut measured = self
            .inner
            .acp
            .load_chat_page_measured(project.clone(), chat, cursor)
            .map_err(invalid)?;
        let before_turns = measured.page.turns.as_slice().len();
        self.finish_loaded_page(&project, &mut measured.page);
        if measured.page.turns.as_slice().len() != before_turns {
            let _ = measured.remeasure_turns();
        }
        Ok(measured)
    }

    pub fn refresh_chat_page_measured(
        &self,
        project_id: &str,
        chat_id: &str,
        prev: &AcpChatPage,
        prev_sizes: &PageSizeCache,
    ) -> AppResult<MeasuredChatPage> {
        let project = SageProjectId::parse(project_id).map_err(invalid)?;
        let chat = SageChatId::parse(chat_id).map_err(invalid)?;
        let mut measured = self
            .inner
            .acp
            .refresh_chat_page_measured(project.clone(), chat, prev, prev_sizes)
            .map_err(invalid)?;
        let before_turns = measured.page.turns.as_slice().len();
        self.finish_loaded_page(&project, &mut measured.page);
        if measured.page.turns.as_slice().len() != before_turns {
            let _ = measured.remeasure_turns();
        }
        Ok(measured)
    }

    pub(crate) fn load_chat_page_measured_for_remote(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<RawMeasuredChatPage> {
        let project = SageProjectId::parse(project_id).map_err(invalid)?;
        let chat = SageChatId::parse(chat_id).map_err(invalid)?;
        let mut measured = self
            .inner
            .acp
            .load_chat_page_measured(project.clone(), chat, None)
            .map_err(invalid)?;
        let raw_turn_count = measured.page.turns.as_slice().len();
        let raw_session_count = measured.page.sessions.as_slice().len();
        self.finish_loaded_page(&project, &mut measured.page);
        Ok(RawMeasuredChatPage {
            measured,
            raw_turn_count,
            raw_session_count,
        })
    }

    pub(crate) fn refresh_chat_page_measured_for_remote(
        &self,
        project_id: &str,
        chat_id: &str,
        prev: &AcpChatPage,
        prev_sizes: &PageSizeCache,
    ) -> AppResult<RawMeasuredChatPage> {
        let project = SageProjectId::parse(project_id).map_err(invalid)?;
        let chat = SageChatId::parse(chat_id).map_err(invalid)?;
        let mut measured = self
            .inner
            .acp
            .refresh_chat_page_measured(project.clone(), chat, prev, prev_sizes)
            .map_err(invalid)?;
        let raw_turn_count = measured.page.turns.as_slice().len();
        let raw_session_count = measured.page.sessions.as_slice().len();
        self.finish_loaded_page(&project, &mut measured.page);
        Ok(RawMeasuredChatPage {
            measured,
            raw_turn_count,
            raw_session_count,
        })
    }

    fn finish_loaded_page(&self, project: &SageProjectId, page: &mut AcpChatPage) {
        if let Some(latest) = page.turns.as_mut_slice().first_mut() {
            let access = self.turn_access(latest.session_id.as_str(), latest.id.as_str());
            latest.access_mode = access.unwrap_or_default();
        }
        if page.next_cursor.is_none() {
            self.append_inherited_fork_turns(project, page);
        }
    }

    pub fn cancel_pending_send(&self, chat_id: &str) -> bool {
        let send = self
            .inner
            .active_sends
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .remove(chat_id);
        let Some(send) = send else {
            return false;
        };
        let engine = self.clone();
        let chat_id = chat_id.to_owned();
        let held = self.hold_sends(&chat_id);
        self.inner.tokio.spawn(async move {
            let project_id = send.end().await;
            if let Some((session_id, turn_id, binding_id)) = engine.open_turn(&project_id, &chat_id)
            {
                engine.cancel_turn_async(project_id, chat_id, session_id, turn_id, binding_id);
            }
            drop(held);
        });
        true
    }

    pub fn is_send_in_flight(&self, chat_id: &str) -> bool {
        self.inner
            .active_sends
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .get(chat_id)
            .is_some_and(|send| !send.delivery.is_finished())
    }

    pub fn send_prompt_async(&self, req: SendPromptRequest, save_first: SaveFirst) {
        let req = Arc::new(req);
        let cancelled = Arc::new(AtomicBool::new(false));
        let send = self.inner.tokio.spawn({
            let (engine, req, cancelled) = (self.clone(), Arc::clone(&req), Arc::clone(&cancelled));
            async move {
                let _ = tokio::task::spawn_blocking(save_first).await;
                if cancelled.load(Ordering::Acquire) {
                    return Ok(());
                }
                engine.send_prompt_with_intent(&req, None, &cancelled).await
            }
        });
        let delivery = send.abort_handle();
        let report = self.inner.tokio.spawn({
            let (engine, req, cancelled) = (self.clone(), Arc::clone(&req), Arc::clone(&cancelled));
            async move {
                let sent = send.await;
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                match sent {
                    Ok(Ok(())) => engine.chat_changed(&req.project_id, &req.chat_id),
                    Ok(Err(err)) => {
                        tracing::warn!(
                            project_id = %req.project_id,
                            chat_id = %req.chat_id,
                            binding_id = %req.binding_id,
                            %err,
                            "send_prompt_inner failed"
                        );
                        engine.emit(HostEvent::SendFailed {
                            chat_id: req.chat_id.clone(),
                            prompt: req.prompt_text.clone(),
                            error: format!("Could not send: {}", err.public_message()),
                        });
                    }
                    Err(err) => tracing::warn!(%err, "send ended early"),
                }
            }
        });
        self.inner
            .active_sends
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                req.chat_id.clone(),
                TrackedSend {
                    project_id: req.project_id.clone(),
                    cancelled,
                    delivery,
                    report,
                },
            );
    }
}

//! An address opened in a live page: the page on screen stays usable until the new one arrives.

use std::sync::mpsc::RecvTimeoutError;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::cdp_pipe::{CommandReply, INPUT_TIMEOUT, IO_TIMEOUT, PAGE_ANSWER_TIMEOUT};
use super::cdp_wire::PIPE_CLOSED_ERR;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::fetch::validate_and_normalize_url;

pub(super) const NAV_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn navigation_timed_out() -> CdpError {
    CdpError::Command("Navigation failed: net::ERR_TIMED_OUT".into())
}

pub(super) enum NavOutcome {
    Committed(FrameSnapshot),
    /// The page on screen stays: the address was a download, or the person chose to stay.
    KeptPage,
    Busy,
}

pub(super) struct StartedNavigation {
    pub seq: u64,
    pub url: String,
    command_id: u64,
    reply: CommandReply,
    started: Instant,
    first_wait: Duration,
    downloads_before: u64,
    page_before: u64,
    has_arrived: bool,
}

impl StartedNavigation {
    /// `None` while the new page has not arrived. The first call waits longer: a fast page is then
    /// handled in one go, and a tab without a page has nothing to draw meanwhile.
    pub(super) fn poll(&mut self, session: &ChromiumSession) -> Option<Result<Value, CdpError>> {
        let wait = std::mem::take(&mut self.first_wait);
        match self.reply.recv_timeout(wait) {
            Ok(answer) => Some(answer),
            Err(RecvTimeoutError::Disconnected) => {
                Some(Err(CdpError::Transport(PIPE_CLOSED_ERR.into())))
            }
            Err(RecvTimeoutError::Timeout) => (!self.has_arrived
                && self.started.elapsed() >= NAV_TIMEOUT
                && !session.bus.asked_within(&session.session_id, NAV_TIMEOUT))
            .then(|| Err(navigation_timed_out())),
        }
    }

    pub(super) fn start(
        session: &mut ChromiumSession,
        seq: u64,
        url: &str,
    ) -> Result<Self, CdpError> {
        let normalized = validate_and_normalize_url(url)
            .map_err(|err| CdpError::Command(err.public_message()))?;
        if session
            .sandbox
            .as_ref()
            .is_some_and(|cfg| !cfg.allows_doc_url(normalized.as_str()))
        {
            return Err(CdpError::Command(
                "Navigation blocked in sandboxed preview.".into(),
            ));
        }
        if session.screencast_active {
            session.ensure_front(true);
        }
        session.drain_and_process_events();
        let downloads_before = super::downloads::download_begin_seq();
        let (command_id, payload) = session.bus.encode_command(
            Some(&session.session_id),
            "Page.navigate",
            json!({ "url": normalized.as_str() }),
        );
        let reply = session
            .bus
            .write_awaiting_reply(command_id, payload.as_bytes(), false)?;
        Ok(Self {
            seq,
            url: normalized.into(),
            command_id,
            reply,
            started: Instant::now(),
            first_wait: if session.last_url.is_empty() {
                NAV_TIMEOUT
            } else {
                PAGE_ANSWER_TIMEOUT
            },
            downloads_before,
            page_before: session.audio.top_frame_nav_gen,
            has_arrived: false,
        })
    }

    pub(super) fn wait_until_free(session: &ChromiumSession, seq: u64) -> Result<Self, CdpError> {
        let (command_id, reply) = ask_whether_free(session)?;
        Ok(Self {
            seq,
            url: session.last_url.clone(),
            command_id,
            reply,
            started: Instant::now(),
            first_wait: Duration::ZERO,
            downloads_before: 0,
            page_before: 0,
            has_arrived: true,
        })
    }

    pub(super) fn finish(
        &mut self,
        session: &mut ChromiumSession,
        answer: Result<Value, CdpError>,
    ) -> Result<NavOutcome, CdpError> {
        session.bus.forget_reply(self.command_id);
        if self.has_arrived {
            let picture = session.capture_frame_with_timeout(IO_TIMEOUT);
            return self.shown_or_busy(session, picture);
        }
        let answer = answer?;
        let frame_id = answer.get("frameId").and_then(Value::as_str);
        if let Some(err) = answer
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
        {
            if err == "net::ERR_ABORTED" {
                if session.bus.take_stayed(&session.session_id) {
                    return Ok(NavOutcome::KeptPage);
                }
                let fid = frame_id
                    .or(session.audio.top_frame_id.as_deref())
                    .map(str::to_owned);
                for _ in 0..20 {
                    session.drain_and_process_events();
                    if super::downloads::has_download_for_navigation(
                        self.downloads_before,
                        fid.as_deref(),
                        &self.url,
                    ) {
                        return Ok(NavOutcome::KeptPage);
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            return Err(CdpError::Command(format!("Navigation failed: {err}")));
        }
        let same_document = answer
            .get("loaderId")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty);
        let already_loaded = session.audio.top_frame_nav_gen != self.page_before
            && session.audio.main_frame_loading == Some(false);
        if !already_loaded {
            session.wait_for_ready_for(frame_id, same_document);
        }
        session.drain_and_process_events();
        let picture = session.capture_frame_with_timeout(INPUT_TIMEOUT);
        self.shown_or_busy(session, picture)
    }

    fn shown_or_busy(
        &mut self,
        session: &ChromiumSession,
        picture: Result<FrameSnapshot, CdpError>,
    ) -> Result<NavOutcome, CdpError> {
        match picture {
            Err(CdpError::Timeout(_)) => {
                self.has_arrived = true;
                (self.command_id, self.reply) = ask_whether_free(session)?;
                Ok(NavOutcome::Busy)
            }
            picture => picture.map(NavOutcome::Committed),
        }
    }
}

fn ask_whether_free(session: &ChromiumSession) -> Result<(u64, CommandReply), CdpError> {
    let (id, payload) = session.bus.encode_command(
        Some(&session.session_id),
        "Runtime.evaluate",
        json!({ "expression": "0" }),
    );
    let reply = session
        .bus
        .write_awaiting_reply(id, payload.as_bytes(), false)?;
    Ok((id, reply))
}

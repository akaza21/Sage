//! An address opened in a live page: the page on screen stays usable until the new one arrives.

use std::sync::mpsc::RecvTimeoutError;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::cdp_pipe::{CommandReply, PAGE_ANSWER_TIMEOUT};
use super::cdp_wire::PIPE_CLOSED_ERR;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::fetch::validate_and_normalize_url;

pub(super) const NAV_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn navigation_timed_out() -> CdpError {
    CdpError::Command("Navigation failed: net::ERR_TIMED_OUT".into())
}

pub(super) enum NavOutcome {
    Committed(FrameSnapshot),
    DownloadStarted,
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
}

impl StartedNavigation {
    /// `None` while the new page has not arrived. The first call waits longer: a fast page is then
    /// handled in one go, and a tab without a page has nothing to draw meanwhile.
    pub(super) fn poll(&mut self) -> Option<Result<Value, CdpError>> {
        let wait = std::mem::take(&mut self.first_wait);
        match self.reply.recv_timeout(wait) {
            Ok(answer) => Some(answer),
            Err(RecvTimeoutError::Disconnected) => {
                Some(Err(CdpError::Transport(PIPE_CLOSED_ERR.into())))
            }
            Err(RecvTimeoutError::Timeout) => {
                (self.started.elapsed() >= NAV_TIMEOUT).then(|| Err(navigation_timed_out()))
            }
        }
    }
}

impl ChromiumSession {
    pub(super) fn start_navigation(
        &mut self,
        seq: u64,
        url: &str,
    ) -> Result<StartedNavigation, CdpError> {
        let normalized = validate_and_normalize_url(url).map_err(CdpError::Command)?;
        if self
            .sandbox
            .as_ref()
            .is_some_and(|cfg| cfg.allowed_url != normalized.as_str())
        {
            return Err(CdpError::Command(
                "Navigation blocked in sandboxed preview.".into(),
            ));
        }
        if self.screencast_active {
            self.ensure_front(true);
        }
        self.drain_and_process_events();
        let downloads_before = super::downloads::download_begin_seq();
        let (command_id, payload) = self.bus.encode_command(
            Some(&self.session_id),
            "Page.navigate",
            json!({ "url": normalized.as_str() }),
        );
        let reply = self
            .bus
            .write_awaiting_reply(command_id, payload.as_bytes(), false)?;
        Ok(StartedNavigation {
            seq,
            url: normalized.into(),
            command_id,
            reply,
            started: Instant::now(),
            first_wait: if self.last_url.is_empty() {
                NAV_TIMEOUT
            } else {
                PAGE_ANSWER_TIMEOUT
            },
            downloads_before,
            page_before: self.audio.top_frame_nav_gen,
        })
    }

    pub(super) fn finish_navigation(
        &mut self,
        nav: &StartedNavigation,
        answer: Result<Value, CdpError>,
    ) -> Result<NavOutcome, CdpError> {
        self.bus.forget_reply(nav.command_id);
        let answer = answer?;
        let frame_id = answer.get("frameId").and_then(Value::as_str);
        if let Some(err) = answer
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty())
        {
            if err == "net::ERR_ABORTED" {
                let fid = frame_id
                    .or(self.audio.top_frame_id.as_deref())
                    .map(str::to_owned);
                for _ in 0..20 {
                    self.drain_and_process_events();
                    if super::downloads::has_download_for_navigation(
                        nav.downloads_before,
                        fid.as_deref(),
                        &nav.url,
                    ) {
                        return Ok(NavOutcome::DownloadStarted);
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
        let already_loaded = self.audio.top_frame_nav_gen != nav.page_before
            && self.audio.main_frame_loading == Some(false);
        if !already_loaded {
            self.wait_for_ready_for(frame_id, same_document);
        }
        self.drain_and_process_events();
        self.capture_frame().map(NavOutcome::Committed)
    }
}

//! Per-command CDP dispatch helpers for `SessionWorker` (`worker.rs`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::SvgRenderer;

use super::LiveFrame;
use super::cdp_input::{ScrollPending, dispatch_key, insert_text};
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::comment_cdp::CommentPickResult;
use super::context_menu::NavHistoryMenu;
use super::find_in_page::FindResult;
use super::preview_fallback::BrowserNavError;
use super::started_navigation::{NavOutcome, StartedNavigation};
use super::warm_start::{WorkerBatch, WorkerCommand, WorkerOutbox};

const MAX_QUEUED_CMDS: usize = 64;
const STARTED_NAV_POLL: Duration = Duration::from_millis(50);
const PICKER_POLL: Duration = Duration::from_millis(10);
const SCREENCAST_RETRY_BACKOFF: Duration = Duration::from_secs(2);

pub(super) fn enqueue_worker_command(
    pending_cmds: &mut VecDeque<(u64, WorkerCommand)>,
    pending_scroll: &mut ScrollPending,
    seq: u64,
    cmd: WorkerCommand,
) {
    use WorkerCommand as C;
    if matches!(&cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload) {
        (pending_scroll.dx, pending_scroll.dy) = (0.0, 0.0);
        pending_cmds.retain(|(_, e)| {
            matches!(
                e,
                C::Autofill { .. }
                    | C::SetScreencast(_)
                    | C::SetViewport(_)
                    | C::SetColorScheme(_)
                    | C::SetFrozen(_)
                    | C::SetMuted(_)
                    | C::SetConsoleSubscribed(_)
            )
        });
    } else if matches!(
        &cmd,
        C::CommentPickElement { .. } | C::CommentPickArea { .. }
    ) {
        pending_cmds.retain(|(_, c)| !matches!(c, C::CommentHover(_, _)));
    } else if is_pointer_move(&cmd) {
        pending_cmds.retain(|(_, c)| !is_pointer_move(c));
    } else if matches!(&cmd, C::SetViewport(_)) {
        pending_cmds.retain(|(_, c)| !matches!(c, C::SetViewport(_) | C::CaptureFrame));
    } else if matches!(&cmd, C::CaptureFrame) {
        pending_cmds.retain(|(_, c)| !matches!(c, C::CaptureFrame));
        if pending_viewport_covers_capture(pending_cmds, seq) {
            return;
        }
    } else if matches!(
        &cmd,
        C::SetColorScheme(_)
            | C::Find { step: 0, .. }
            | C::ClearFind
            | C::SetScreencast(_)
            | C::SetFrozen(_)
            | C::SetMuted(_)
            | C::CommentHover(_, _)
            | C::SetConsoleSubscribed(_)
            | C::SyncSandboxMarks(_)
    ) {
        let tag = std::mem::discriminant(&cmd);
        pending_cmds.retain(|(_, c)| std::mem::discriminant(c) != tag);
    }
    if pending_cmds.len() >= MAX_QUEUED_CMDS
        && let Some(pos) = pending_cmds
            .iter()
            .position(|(_, c)| !matches!(c, C::Autofill { .. } | C::SetScreencast(_)))
    {
        pending_cmds.remove(pos);
    }
    pending_cmds.push_back((seq, cmd));
}

fn pending_viewport_covers_capture(cmds: &VecDeque<(u64, WorkerCommand)>, seq: u64) -> bool {
    use WorkerCommand as C;
    cmds.iter()
        .rposition(|(s, c)| *s == seq && matches!(c, C::SetViewport(_)))
        .is_some_and(|i| {
            cmds.iter()
                .skip(i + 1)
                .all(|(_, c)| matches!(c, C::SetFrozen(_) | C::SetScreencast(_) | C::SetMuted(_)))
        })
}

fn is_pointer_move(cmd: &WorkerCommand) -> bool {
    matches!(
        cmd,
        WorkerCommand::Pointer {
            kind: "mouseMoved",
            ..
        }
    )
}

pub(super) struct WorkerCtx {
    pub svg: SvgRenderer,
    pub out: WorkerOutbox,
    pub is_sandbox: bool,
    pub screencast_enabled: bool,
    pub frozen: bool,
    pub screencast_failures: u8,
    pub screencast_retry_at: Option<Instant>,
    pub started_nav: Option<StartedNavigation>,
}

impl WorkerCtx {
    pub(super) fn ensure_screencast(&mut self, s: &mut ChromiumSession) {
        s.ensure_front(false);
        if s.screencast_active
            || self.screencast_failures >= 2
            || self.screencast_retry_at.is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        match s.start_screencast() {
            Ok(()) => (self.screencast_failures, self.screencast_retry_at) = (0, None),
            Err(err) => {
                self.screencast_failures += 1;
                self.screencast_retry_at = Some(Instant::now() + SCREENCAST_RETRY_BACKOFF);
                tracing::warn!(error = %err.into_message(), "Page.startScreencast retry failed");
            }
        }
    }
    pub(super) fn ok(&self, f: impl FnOnce(&mut WorkerBatch)) -> bool {
        self.out.push(f);
        true
    }

    pub(super) fn err(&self, seq: u64, err: CdpError, is_navigation: bool) -> bool {
        let dead = err.is_transport();
        self.out
            .push(|b| b.error = Some((seq, err.into_message(), dead, is_navigation)));
        !dead
    }

    pub(super) fn frame(
        &self,
        seq: u64,
        res: Result<FrameSnapshot, CdpError>,
        is_navigation: bool,
    ) -> bool {
        let seq = if self.started_nav.is_some() { 0 } else { seq };
        match res.map(|snap| LiveFrame::decode(snap, self.is_sandbox, &self.svg)) {
            Ok(Ok(frame)) => self.ok(|b| {
                let waiting_seq = b.frame.as_ref().map_or(0, |(waiting, _)| *waiting);
                b.nav_meta = None;
                b.frame = Some((if seq == 0 { waiting_seq } else { seq }, frame));
            }),
            Ok(Err(msg)) => self.ok(|b| b.error = Some((seq, msg, false, is_navigation))),
            Err(err) => self.err(seq, err, is_navigation),
        }
    }

    pub(super) fn finish_started_navigation(&mut self, s: &mut ChromiumSession) -> bool {
        let Some(mut nav) = self.started_nav.take() else {
            return true;
        };
        let Some(answer) = nav.poll(s) else {
            self.started_nav = Some(nav);
            return true;
        };
        let outcome = nav.finish(s, answer);
        s.bus.end_leaving(&s.session_id);
        match outcome {
            Ok(NavOutcome::Committed(snap)) => self.frame(nav.seq, Ok(snap), true),
            Ok(NavOutcome::KeptPage) => self.ok(|b| b.download_nav = Some(nav.seq)),
            Err(err) => self.navigation_failed(nav.seq, &nav.url, err),
        }
    }

    fn navigation_failed(&self, seq: u64, url: &str, err: CdpError) -> bool {
        if err.is_transport() || self.is_sandbox {
            return self.err(seq, err, true);
        }
        let nav_err = BrowserNavError::classify(url, &err.into_message());
        self.ok(|b| b.nav_error = Some((seq, nav_err)))
    }

    pub(super) fn unit(&self, seq: u64, res: Result<(), CdpError>) -> bool {
        match res {
            Err(e) if e.is_transport() => self.err(seq, e, false),
            _ => true,
        }
    }

    fn answer<T>(
        &self,
        seq: u64,
        res: Result<T, CdpError>,
        note: impl FnOnce(&mut WorkerBatch, T),
    ) -> bool {
        match res {
            Ok(value) => self.ok(|b| note(b, value)),
            Err(e) => self.unit(seq, Err(e)),
        }
    }

    fn input_frame(&self, seq: u64, res: Result<Option<FrameSnapshot>, CdpError>) -> bool {
        match res {
            Ok(Some(snap)) => self.frame(seq, Ok(snap), false),
            Ok(None) => true,
            Err(e) => self.err(seq, e, false),
        }
    }

    /// How long the worker sleeps while the page owes it an answer.
    pub(super) fn answer_poll(&self, s: &ChromiumSession) -> Option<Duration> {
        let is_opening = self.started_nav.is_some().then_some(STARTED_NAV_POLL);
        s.picker_ask.as_ref().map(|_| PICKER_POLL).or(is_opening)
    }

    pub(super) fn optional_frame(&self, res: Result<Option<FrameSnapshot>, CdpError>) -> bool {
        match res {
            Err(e) => self.unit(0, Err(e)),
            res => self.input_frame(0, res),
        }
    }

    fn comment_pick(&self, seq: u64, res: Result<CommentPickResult, CdpError>) -> bool {
        match res {
            Err(e) if e.is_transport() => self.err(seq, e, false),
            res => self.ok(|b| b.comment_pick = Some((seq, res.map_err(CdpError::into_message)))),
        }
    }

    pub(super) fn run(&mut self, s: &mut ChromiumSession, seq: u64, cmd: WorkerCommand) -> bool {
        use WorkerCommand as C;
        if matches!(
            &cmd,
            C::Navigate(_)
                | C::GoBack
                | C::GoForward
                | C::Reload
                | C::GoToHistoryEntry(_)
                | C::StopLoading
        ) {
            self.started_nav = None;
        }
        let from_person = match &cmd {
            C::Pointer {
                kind, click_count, ..
            } => *kind != "mouseMoved" || *click_count > 0,
            C::SaveLinkAs(_) | C::OpenLinkAt(..) | C::Key(_) | C::InsertText(_) => true,
            _ => false,
        };
        if from_person && let Some(frame_id) = s.audio.top_frame_id.as_deref() {
            super::downloads::note_user_browser_gesture(frame_id);
        }
        match cmd {
            C::Navigate(url) => {
                (self.screencast_failures, self.screencast_retry_at) = (0, None);
                match StartedNavigation::start(s, seq, &url) {
                    Ok(nav) => {
                        self.started_nav = Some(nav);
                        self.finish_started_navigation(s)
                    }
                    Err(e) => self.navigation_failed(seq, &url, e),
                }
            }
            C::CaptureFrame => self.frame(seq, s.capture_frame(), false),
            C::GoBack => self.frame(seq, s.go_back(), true),
            C::GoForward => self.frame(seq, s.go_forward(), true),
            C::ListNavHistory { forward } => {
                self.answer(seq, s.list_nav_history(forward), |b, entries| {
                    if !entries.is_empty() {
                        b.nav_history = Some(NavHistoryMenu { forward, entries });
                    }
                })
            }
            C::GoToHistoryEntry(id) => self.frame(seq, s.go_to_history_entry(id), true),
            C::PageContextHitTest { x, y, local_pos } => {
                self.answer(seq, s.page_context_hit_test(x, y), |b, hit| {
                    b.page_context_hit = Some((local_pos, hit));
                })
            }
            C::Reload => self.frame(seq, s.reload(), true),
            C::StopLoading => {
                let res = s.stop_loading();
                s.bus.end_leaving(&s.session_id);
                self.unit(seq, res)
            }
            C::SetViewport(vp) => match s.set_viewport(vp) {
                Err(CdpError::Timeout(_)) => true,
                res => self.frame(seq, res, false),
            },
            C::SetColorScheme(dark) => self.frame(seq, s.set_color_scheme(dark), false),
            C::Pointer {
                kind,
                x,
                y,
                click_count,
                capture,
            } => {
                let res = s.pointer_event(kind, x, y, click_count, capture);
                if kind == "mouseReleased" {
                    s.read_page_picker();
                }
                self.input_frame(seq, res)
            }
            C::SaveLinkAs(href) => {
                if let Some(tab) = s.audio.top_frame_id.as_deref() {
                    super::downloads_ops::note_link_to_save_as(tab);
                }
                self.unit(seq, s.trigger_link_download(&href))
            }
            C::OpenLinkAt(x, y) => self.answer(seq, s.link_url_at(x, y), |b, url| {
                if b.new_tab_urls.len() < 4 {
                    b.new_tab_urls.extend(url);
                }
            }),
            C::Key(spec) => {
                let may_open = matches!(&*spec.key, "enter" | "space" | "down" | "up" | "f4");
                let res = dispatch_key(s, &spec);
                if may_open || s.picker_page.is_some() {
                    s.read_page_picker();
                }
                self.input_frame(seq, res)
            }
            C::AnswerPicker(chosen) => {
                s.picker_page = None;
                s.answer_page_picker(chosen.as_ref());
                true
            }
            C::InsertText(text) => self.input_frame(seq, insert_text(s, &text)),
            C::ReadSelection(intent) => self.answer(seq, s.read_sandbox_selection(), |b, text| {
                b.sandbox_selections.push((intent, text));
            }),
            C::SyncSandboxMarks(marks) => self.optional_frame(s.sync_sandbox_marks(&marks)),
            C::Find { query, step } => match s.find_in_page(&query, step) {
                Ok((res, snap)) => {
                    self.ok(|b| b.find = Some((seq, res))) && self.frame(0, Ok(snap), false)
                }
                Err(e) if e.is_transport() => self.err(seq, e, false),
                Err(e) => {
                    tracing::warn!(error = %e.into_message(), "find_in_page failed");
                    let failed = FindResult {
                        error: true,
                        ..Default::default()
                    };
                    self.ok(|b| b.find = Some((seq, failed)))
                }
            },
            C::ClearFind => self.optional_frame(s.clear_find_in_page().map(Some)),
            C::CommentHover(x, y) => self.answer(seq, s.hover_comment_node(x, y), |b, rect| {
                b.comment_hover = Some(rect);
            }),
            C::CommentPickElement { x, y, tab_id } => {
                let picked = s.pick_comment_element(x, y, &tab_id, &self.svg);
                self.comment_pick(seq, picked)
            }
            C::CommentPickArea { x, y, w, h, tab_id } => {
                let picked = s.pick_comment_area(x, y, w, h, &tab_id, &self.svg);
                self.comment_pick(seq, picked)
            }
            C::SetConsoleSubscribed(enable) => self.unit(seq, s.set_console_subscribed(enable)),
            C::SetScreencast(enable) => {
                self.screencast_enabled = enable;
                let res = if enable {
                    (self.screencast_failures, self.screencast_retry_at) = (0, None);
                    s.start_screencast()
                } else {
                    s.stop_screencast()
                };
                self.unit(seq, res)
            }
            C::SetFrozen(next_frozen) => {
                self.frozen = next_frozen;
                if next_frozen {
                    self.screencast_enabled = false;
                } else {
                    (self.screencast_failures, self.screencast_retry_at) = (0, None);
                }
                s.set_frozen(next_frozen);
                true
            }
            C::SetMuted(muted) => {
                if muted {
                    self.ok(|b| b.audible = Some(false));
                }
                let sandboxed = s.sandbox.is_some();
                let res = s.audio.set_muted(&s.bus, &s.session_id, sandboxed, muted);
                self.unit(seq, res)
            }
            C::Autofill {
                expected_origin,
                username,
                password,
                reply,
            } => match s.autofill_credentials(&expected_origin, &username, &password) {
                Ok((outcome, snap)) => {
                    let _ = reply.send(Ok(outcome));
                    self.input_frame(seq, Ok(snap))
                }
                Err(e) => {
                    let _ = reply.send(Err(e.clone().into_message()));
                    self.unit(seq, Err(e))
                }
            },
        }
    }
}

//! Per-command CDP dispatch helpers for `SessionWorker` (`worker.rs`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::SvgRenderer;

use super::LiveFrame;
use super::cdp_input::{ScrollPending, dispatch_key, insert_text};
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::preview_fallback::BrowserNavError;
use super::started_navigation::{NavOutcome, StartedNavigation};
use super::warm_start::{WorkerBatch, WorkerCommand, WorkerOutbox};

const MAX_QUEUED_CMDS: usize = 64;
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
        let Some(answer) = nav.poll() else {
            self.started_nav = Some(nav);
            return true;
        };
        match nav.finish(s, answer) {
            Ok(NavOutcome::Committed(snap)) => self.frame(nav.seq, Ok(snap), true),
            Ok(NavOutcome::DownloadStarted) => self.ok(|b| b.download_nav = Some(nav.seq)),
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

    pub(super) fn run(&mut self, s: &mut ChromiumSession, seq: u64, cmd: WorkerCommand) -> bool {
        use WorkerCommand as C;
        let is_nav = matches!(&cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload);
        if is_nav || matches!(&cmd, C::GoToHistoryEntry(_) | C::StopLoading) {
            self.started_nav = None;
        }
        let err = match cmd {
            C::Navigate(url) => {
                (self.screencast_failures, self.screencast_retry_at) = (0, None);
                match StartedNavigation::start(s, seq, &url) {
                    Ok(nav) => {
                        self.started_nav = Some(nav);
                        return self.finish_started_navigation(s);
                    }
                    Err(e) => return self.navigation_failed(seq, &url, e),
                }
            }
            C::CaptureFrame => return self.frame(seq, s.capture_frame(), false),
            C::GoBack => return self.frame(seq, s.go_back(), true),
            C::GoForward => return self.frame(seq, s.go_forward(), true),
            C::ListNavHistory { forward } => match s.list_nav_history(forward) {
                Ok(entries) if !entries.is_empty() => {
                    return self.ok(|b| {
                        b.nav_history =
                            Some(super::context_menu::NavHistoryMenu { forward, entries });
                    });
                }
                Err(e) if e.is_transport() => e,
                _ => return true,
            },
            C::GoToHistoryEntry(id) => return self.frame(seq, s.go_to_history_entry(id), true),
            C::PageContextHitTest { x, y, local_pos } => match s.page_context_hit_test(x, y) {
                Ok(hit) => return self.ok(|b| b.page_context_hit = Some((local_pos, hit))),
                Err(e) if e.is_transport() => e,
                _ => return true,
            },
            C::Reload => return self.frame(seq, s.reload(), true),
            C::StopLoading => return self.unit(seq, s.stop_loading()),
            C::SetViewport(vp) => {
                return match s.set_viewport(vp) {
                    Err(CdpError::Timeout(_)) => true,
                    res => self.frame(seq, res, false),
                };
            }
            C::SetColorScheme(dark) => return self.frame(seq, s.set_color_scheme(dark), false),
            C::Pointer {
                kind,
                x,
                y,
                click_count,
                capture,
            } => {
                if kind != "mouseMoved" || click_count > 0 {
                    note_gesture(s);
                }
                match s.pointer_event(kind, x, y, click_count, capture) {
                    Ok(Some(snap)) => return self.frame(seq, Ok(snap), false),
                    Ok(None) => return true,
                    Err(e) => e,
                }
            }
            C::SaveLinkAs(href) => {
                note_gesture(s);
                if let Some(tab) = s.audio.top_frame_id.as_deref() {
                    super::downloads_ops::note_link_to_save_as(tab);
                }
                return self.unit(seq, s.trigger_link_download(&href));
            }
            C::OpenLinkAt(x, y) => {
                note_gesture(s);
                match s.link_url_at(x, y) {
                    Ok(Some(url)) => {
                        return self.ok(|b| {
                            if b.new_tab_urls.len() < 4 {
                                b.new_tab_urls.push(url);
                            }
                        });
                    }
                    Err(e) if e.is_transport() => e,
                    _ => return true,
                }
            }
            C::Key(spec) => {
                note_gesture(s);
                match dispatch_key(s, &spec) {
                    Ok(Some(snap)) => return self.frame(seq, Ok(snap), false),
                    Ok(None) => return true,
                    Err(e) => e,
                }
            }
            C::InsertText(text) => {
                note_gesture(s);
                match insert_text(s, &text) {
                    Ok(Some(snap)) => return self.frame(seq, Ok(snap), false),
                    Ok(None) => return true,
                    Err(e) => e,
                }
            }
            C::ReadSelection(intent) => match s.read_sandbox_selection() {
                Ok(text) => return self.ok(|b| b.sandbox_selections.push((intent, text))),
                Err(e) if e.is_transport() => e,
                Err(_) => return true,
            },
            C::SyncSandboxMarks(marks) => match s.sync_sandbox_marks(&marks) {
                Ok(Some(snap)) => return self.frame(0, Ok(snap), false),
                Ok(None) => return true,
                Err(e) if e.is_transport() => e,
                Err(_) => return true,
            },
            C::Find { query, step } => match s.find_in_page(&query, step) {
                Ok((res, snap)) => {
                    // JJ2: decode frame first and push match count + updated frame atomically in
                    // one outbox batch so the count and page highlights always update together.
                    match LiveFrame::decode(snap, self.is_sandbox, &self.svg) {
                        Ok(frame) => {
                            return self.ok(|b| {
                                b.find = Some((seq, res));
                                b.nav_meta = None;
                                b.frame = Some((0, frame));
                            });
                        }
                        Err(msg) => {
                            return self.ok(|b| {
                                b.find = Some((seq, res));
                                b.error = Some((0, msg, false, false));
                            });
                        }
                    }
                }
                Err(e) if e.is_transport() => e,
                Err(e) => {
                    tracing::warn!(error = %e.into_message(), "find_in_page failed");
                    return self.ok(|b| {
                        b.find = Some((
                            seq,
                            super::find_in_page::FindResult {
                                error: true,
                                ..Default::default()
                            },
                        ));
                    });
                }
            },
            C::ClearFind => match s.clear_find_in_page() {
                Ok(snap) => return self.frame(0, Ok(snap), false),
                Err(e) if e.is_transport() => e,
                _ => return true,
            },
            C::CommentHover(x, y) => match s.hover_comment_node(x, y) {
                Ok(rect) => return self.ok(|b| b.comment_hover = Some(rect)),
                Err(e) if e.is_transport() => e,
                Err(_) => return true,
            },
            C::CommentPickElement { .. } | C::CommentPickArea { .. } => {
                let res = match cmd {
                    C::CommentPickElement { x, y, tab_id } => {
                        s.pick_comment_element(x, y, &tab_id, &self.svg)
                    }
                    C::CommentPickArea { x, y, w, h, tab_id } => {
                        s.pick_comment_area(x, y, w, h, &tab_id, &self.svg)
                    }
                    _ => unreachable!(),
                };
                match res {
                    Ok(pick) => return self.ok(|b| b.comment_pick = Some((seq, Ok(pick)))),
                    Err(e) if e.is_transport() => e,
                    Err(e) => {
                        return self.ok(|b| b.comment_pick = Some((seq, Err(e.into_message()))));
                    }
                }
            }
            C::SetConsoleSubscribed(enable) => {
                return self.unit(seq, s.set_console_subscribed(enable));
            }
            C::SetScreencast(enable) => {
                self.screencast_enabled = enable;
                if enable {
                    (self.screencast_failures, self.screencast_retry_at) = (0, None);
                }
                let res = if enable {
                    s.start_screencast()
                } else {
                    s.stop_screencast()
                };
                return self.unit(seq, res);
            }
            C::SetFrozen(next_frozen) => {
                self.frozen = next_frozen;
                if next_frozen {
                    self.screencast_enabled = false;
                } else {
                    (self.screencast_failures, self.screencast_retry_at) = (0, None);
                }
                s.set_frozen(next_frozen);
                return true;
            }
            C::SetMuted(muted) => {
                if muted {
                    let _ = self.ok(|b| b.audible = Some(false));
                }
                return self.unit(
                    seq,
                    s.audio
                        .set_muted(&s.bus, &s.session_id, s.sandbox.is_some(), muted),
                );
            }
            C::Autofill {
                expected_origin,
                username,
                password,
                reply,
            } => match s.autofill_credentials(&expected_origin, &username, &password) {
                Ok((outcome, snap)) => {
                    let _ = reply.send(Ok(outcome));
                    return snap.is_none_or(|frame| self.frame(seq, Ok(frame), false));
                }
                Err(e) => {
                    let dead = e.is_transport();
                    let _ = reply.send(Err(e.clone().into_message()));
                    if dead { e } else { return true }
                }
            },
        };
        self.err(seq, err, is_nav)
    }
}

fn note_gesture(s: &ChromiumSession) {
    if let Some(fid) = s.audio.top_frame_id.as_deref() {
        super::downloads::note_user_browser_gesture(fid);
    }
}

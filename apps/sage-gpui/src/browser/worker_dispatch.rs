//! Per-command CDP dispatch helpers for `SessionWorker` (`worker.rs`).

use gpui::SvgRenderer;

use super::LiveFrame;
use super::cdp_input::{dispatch_key, insert_text};
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::preview_fallback::BrowserNavError;
use super::warm_start::{WorkerBatch, WorkerCommand, WorkerOutbox};

pub(super) struct WorkerCtx {
    pub svg: SvgRenderer,
    pub out: WorkerOutbox,
    pub is_sandbox: bool,
}

impl WorkerCtx {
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
        match res.map(|snap| LiveFrame::decode(snap, &self.svg)) {
            Ok(Ok(frame)) => self.ok(|b| b.frame = Some((seq, frame))),
            Ok(Err(msg)) => self.ok(|b| b.error = Some((seq, msg, false, is_navigation))),
            Err(err) => self.err(seq, err, is_navigation),
        }
    }

    pub(super) fn unit(&self, seq: u64, res: Result<(), CdpError>) -> bool {
        match res {
            Err(e) if e.is_transport() => self.err(seq, e, false),
            _ => true,
        }
    }

    pub(super) fn run(
        &self,
        s: &mut ChromiumSession,
        seq: u64,
        cmd: WorkerCommand,
        screencast_enabled: &mut bool,
        frozen: &mut bool,
    ) -> bool {
        use WorkerCommand as C;
        let is_nav = matches!(&cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload);
        let err = match cmd {
            C::Navigate(url) => match s.navigate(&url) {
                Ok(super::chromium_nav::NavOutcome::Committed(snap)) => {
                    return self.frame(seq, Ok(snap), true);
                }
                Ok(super::chromium_nav::NavOutcome::DownloadStarted) => {
                    return self.ok(|b| b.download_nav = Some(seq));
                }
                Err(e) if e.is_transport() || self.is_sandbox => e,
                Err(e) => {
                    let nav_err = BrowserNavError::classify(&url, &e.into_message());
                    return self.ok(|b| b.nav_error = Some((seq, nav_err)));
                }
            },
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
                return self.frame(seq, s.set_viewport(vp), false);
            }
            C::SetColorScheme(dark) => return self.frame(seq, s.set_color_scheme(dark), false),
            C::Click(x, y) => {
                note_gesture(s);
                return self.frame(seq, s.click_at(x, y), false);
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
                return self.frame(seq, dispatch_key(s, &spec), false);
            }
            C::InsertText(text) => {
                note_gesture(s);
                return self.frame(seq, insert_text(s, &text), false);
            }
            C::Find { query, step } => match s.find_in_page(&query, step) {
                Ok((res, snap)) => {
                    // JJ2: decode frame first and push match count + updated frame atomically in
                    // one outbox batch so the count and page highlights always update together.
                    match LiveFrame::decode(snap, &self.svg) {
                        Ok(frame) => {
                            return self.ok(|b| {
                                b.find = Some((seq, res));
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
            C::CommentPickElement { x, y, tab_id } => {
                match s.pick_comment_element(x, y, &tab_id, &self.svg) {
                    Ok(pick) => return self.ok(|b| b.comment_pick = Some((seq, Ok(pick)))),
                    Err(e) if e.is_transport() => e,
                    Err(e) => {
                        return self.ok(|b| b.comment_pick = Some((seq, Err(e.into_message()))));
                    }
                }
            }
            C::CommentPickArea { x, y, w, h, tab_id } => {
                match s.pick_comment_area(x, y, w, h, &tab_id, &self.svg) {
                    Ok(pick) => return self.ok(|b| b.comment_pick = Some((seq, Ok(pick)))),
                    Err(e) if e.is_transport() => e,
                    Err(e) => {
                        return self.ok(|b| b.comment_pick = Some((seq, Err(e.into_message()))));
                    }
                }
            }
            C::RefreshAnnotationRects(items) => match s.refresh_annotation_rects(&items) {
                Ok(rects) => return self.ok(|b| b.annotation_rects = Some((seq, rects))),
                Err(e) if e.is_transport() => e,
                Err(_) => return true,
            },
            C::SetConsoleSubscribed(enable) => {
                return self.unit(seq, s.set_console_subscribed(enable));
            }
            C::SetScreencast(enable) => {
                *screencast_enabled = enable;
                let res = if enable {
                    s.start_screencast()
                } else {
                    s.stop_screencast()
                };
                return self.unit(seq, res);
            }
            C::SetFrozen(next_frozen) => {
                *frozen = next_frozen;
                if next_frozen {
                    *screencast_enabled = false;
                }
                return self.unit(seq, s.set_frozen(next_frozen));
            }
            C::SetMuted(muted) => {
                if muted {
                    let _ = self.ok(|b| b.audible = Some(false));
                }
                return self.unit(seq, s.set_muted(muted));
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

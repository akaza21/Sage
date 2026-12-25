use std::time::Duration;

use gpui::{App, Context, Focusable as _, Window};
use sage_acp_store::OpenRequest;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::UiTheme;

use super::{FADE_OUT, KeptReply, Layer, Mode, Notch};
use crate::requests::{RequestCard, RequestTextBox};
use crate::shell::titlebar_parts::editor_command_center_label;
use crate::state::{ANSWER_HOLD, ActiveOverlay, SurfacePage, WorkbenchState};
use crate::theme::DarkThemePreset;

const ARRIVAL_STAYS: Duration = Duration::from_secs(8);

#[derive(PartialEq, Default)]
pub(super) struct Seen {
    pub(super) waiting: Vec<String>,
    pub(super) held: Vec<String>,
    pub(super) visible_chats: Vec<String>,
    pub(super) on_now: bool,
    pub(super) on_first_page: bool,
    pub(super) is_editor: bool,
    pub(super) covered: bool,
    notices: bool,
    pub(super) searching: Option<ActiveOverlay>,
    rail_revision: u64,
    palette: Option<(UiTheme, DarkThemePreset)>,
    pub(super) search_label: String,
}

impl Seen {
    pub(super) fn capture(state: &WorkbenchState) -> Self {
        let mode = state.window_mode;
        let requests = &state.open_requests;
        Self {
            waiting: requests
                .waiting()
                .map(|request| request.request_id.as_str().to_owned())
                .collect(),
            held: requests
                .held()
                .iter()
                .map(|held| held.request_id().to_owned())
                .collect(),
            visible_chats: match (mode, state.surface_page) {
                (WorkbenchWindowMode::Agent, _) => state.visible_chat_ids(),
                (WorkbenchWindowMode::Surface, SurfacePage::Threads) => {
                    requests.peeked_chats().to_vec()
                }
                (WorkbenchWindowMode::Editor, _) if state.shows_editor_chat() => {
                    let shown = state.editor_chat().map(|(chat, _)| chat.to_owned());
                    shown.into_iter().collect()
                }
                _ => Vec::new(),
            },
            on_now: mode == WorkbenchWindowMode::Surface && state.surface_page == SurfacePage::Now,
            on_first_page: state.shows_first_page(),
            is_editor: mode == WorkbenchWindowMode::Editor,
            notices: state.surface_prefs.request_notices,
            covered: state.overlay.is_some() || state.lightbox.is_some(),
            searching: state.overlay.filter(|overlay| overlay.is_in_notch()),
            rail_revision: state.rail_revision,
            palette: Some((state.theme, state.dark_preset)),
            search_label: if mode == WorkbenchWindowMode::Editor {
                editor_command_center_label(state)
            } else {
                "Search threads".to_owned()
            },
        }
    }

    fn announces(&self) -> bool {
        self.notices && !self.on_now
    }

    fn shows(&self, request: &OpenRequest) -> bool {
        let chat = request.item.chat_id.as_str();
        self.visible_chats.iter().any(|visible| visible == chat)
    }
}

impl Notch {
    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seen = Seen::capture(self.state.read(cx));
        if seen == self.seen {
            return;
        }
        self.seen = seen;
        if self.layer.mode == Mode::Rest && self.seen.on_first_page {
            self.hovered = false;
        }
        self.refresh(cx);
        let fresh = self.find_unannounced(cx);
        let gone = self.layer.request.as_ref().is_some_and(|(request, _)| {
            let id = request.request_id.as_str();
            !self.seen.waiting.iter().any(|waiting| waiting == id)
        });
        let first = self.waiting.first().map(|(request, _)| request.clone());
        match self.layer.mode {
            mode if let Some(overlay) = self.seen.searching => match (overlay, mode) {
                (ActiveOverlay::ChatSearch, Mode::Search) => self.prepare_rows(cx),
                (ActiveOverlay::ChatSearch, _) => {
                    self.quick_open.update(cx, |quick, _| quick.close());
                    self.start_search(window, cx);
                }
                (_, Mode::QuickOpen) => self
                    .quick_open
                    .update(cx, |quick, cx| quick.switch_to(overlay, window, cx)),
                _ => {
                    self.show(Mode::QuickOpen, None, window, cx);
                    let focused = window.focused(cx);
                    let focused = focused.filter(|it| *it != self.search.input.focus_handle(cx));
                    self.quick_open
                        .update(cx, |quick, cx| quick.open(overlay, focused, window, cx));
                }
            },
            Mode::Search | Mode::QuickOpen => {
                self.quick_open.update(cx, |quick, _| quick.close());
                let next = if self.can_undo() {
                    Mode::Answered
                } else {
                    Mode::Rest
                };
                self.show(next, None, window, cx);
            }
            Mode::Open if self.seen.covered => self.close(window, cx),
            Mode::Open if gone => {
                self.return_typed_reply(window, cx);
                self.close(window, cx);
            }
            Mode::Open if self.layer.request.is_none() && first.is_some() => {
                self.give_focus_back(window, cx);
                self.show(Mode::Arrived, first, window, cx);
            }
            Mode::Arrived
                if gone
                    || !self.seen.announces()
                    || self
                        .layer
                        .request
                        .as_ref()
                        .is_some_and(|(r, _)| self.seen.shows(r)) =>
            {
                self.show(Mode::Rest, None, window, cx);
            }
            Mode::Rest if self.seen.announces() && !fresh.is_empty() => {
                let request = self.find_waiting(&fresh[0]);
                self.show(Mode::Arrived, request, window, cx);
            }
            Mode::Answered => self.arrived_meanwhile.extend(fresh),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn refresh(&mut self, cx: &App) {
        let state = self.state.read(cx);
        self.waiting = state
            .open_requests
            .waiting()
            .filter(|request| !self.seen.shows(request))
            .filter_map(|request| Some((request.clone(), RequestCard::new(state, request)?)))
            .collect();
        if let Some((request, card)) = &mut self.layer.request
            && let Some(current) = RequestCard::new(state, request)
        {
            *card = current;
        }
    }

    pub(super) fn find_unannounced(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let fresh = self
            .waiting
            .iter()
            .map(|(request, _)| request.request_id.as_str())
            .filter(|id| !self.announced.contains(*id))
            .map(str::to_owned)
            .collect();
        let list = self.state.read(cx).open_requests.list();
        self.announced = list
            .iter()
            .map(|request| request.request_id.as_str().to_owned())
            .collect();
        let ended = |id: &String, _: &mut KeptReply| !self.announced.contains(id);
        let unsent: Vec<_> = self.kept_replies.extract_if(ended).collect();
        for (_, reply) in unsent {
            self.state.update(cx, |state, cx| {
                state.return_typed_text(reply.chat, reply.text, cx);
            });
        }
        fresh
    }

    pub(super) fn find_waiting(&self, id: &str) -> Option<OpenRequest> {
        self.waiting
            .iter()
            .find(|(request, _)| request.request_id.as_str() == id)
            .map(|(request, _)| request.clone())
    }

    pub(super) fn show(
        &mut self,
        mode: Mode,
        request: Option<OpenRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_reply(cx);
        let state = self.state.read(cx);
        let request = request.and_then(|r| RequestCard::new(state, &r).map(|card| (r, card)));
        if mode == Mode::Open {
            let id = request.as_ref().map(|(r, _)| r.request_id.as_str());
            let kept = id.and_then(|id| self.kept_replies.remove(id));
            let title = request.as_ref().map_or("", |(_, card)| card.title.as_str());
            let hint = format!("Or reply to {title}…");
            self.reply.update(cx, |reply, cx| {
                reply.set_placeholder(hint, window, cx);
                reply.set_value(kept.map_or(String::new(), |kept| kept.text), window, cx);
            });
        }
        let next = Layer {
            seq: self.layer.seq + 1,
            mode,
            request,
            text: RequestTextBox::default(),
        };
        let old = std::mem::replace(&mut self.layer, next);
        if !cx.reduce_motion() {
            self.leaving = Some(old);
            self.leave_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FADE_OUT).await;
                let _ = this.update(cx, |this, cx| {
                    this.leaving = None;
                    cx.notify();
                });
            }));
        }
        self.shown_at = cx.background_executor().now();
        (self.selected, self.picked) = (None, None);
        (self.pick_task, self.reply_error) = (None, None);
        self.shrink_after(
            match mode {
                Mode::Rest | Mode::Open | Mode::Search | Mode::QuickOpen => None,
                Mode::Arrived => Some(ARRIVAL_STAYS),
                Mode::Answered => self
                    .sent
                    .as_ref()
                    .map(|sent| ANSWER_HOLD.saturating_sub(self.shown_at - sent.at)),
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn shrink_after(
        &mut self,
        stays: Option<Duration>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overdue = false;
        self.shrink_task = stays.map(|stays| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(stays).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.overdue = true;
                    this.shrink_unless_hovered(window, cx);
                });
            })
        });
    }

    pub(super) fn shrink_unless_hovered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overdue || self.hovered {
            return;
        }
        let meanwhile = std::mem::take(&mut self.arrived_meanwhile);
        let next = meanwhile.iter().find_map(|id| self.find_waiting(id));
        match next.filter(|_| self.layer.mode == Mode::Answered && self.seen.announces()) {
            Some(request) => self.show(Mode::Arrived, Some(request), window, cx),
            None => self.show(Mode::Rest, None, window, cx),
        }
    }
}

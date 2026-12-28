//! Asks a page about its open list or calendar, and waits for the page only before a click that follows.

use std::sync::mpsc::TryRecvError;
use std::time::Instant;

use serde_json::{Value, json};

use super::cdp_input::{KeyInputSpec, dispatch_key, finish_input};
use super::cdp_pipe::{IO_TIMEOUT, PAGE_ANSWER_TIMEOUT};
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::find_in_page::ISOLATED_WORLD;
use super::page_picker::{PagePicker, PickerAsk, PickerStep};
use super::worker_dispatch::WorkerCtx;

const PICKER_JS: &str = include_str!("page_picker.js");

impl ChromiumSession {
    fn page(&self) -> (u64, Option<String>) {
        (
            self.audio.top_frame_nav_gen,
            self.audio.last_top_url.clone(),
        )
    }

    pub(super) fn finish_closing_picker(&mut self) -> Result<Option<FrameSnapshot>, CdpError> {
        let is_closing = |ask: &mut PickerAsk| ask.step == PickerStep::Answer;
        let Some(ask) = self.picker_ask.take_if(is_closing) else {
            return Ok(None);
        };
        let reply = ask.reply.recv_timeout(PAGE_ANSWER_TIMEOUT);
        self.bus.forget_reply(ask.id);
        match reply {
            Ok(Ok(is_open)) if is_open["result"]["value"] == true => self.close_field(),
            _ => Ok(None),
        }
    }

    /// Asks without waiting: a page that is being left answers only when the next one arrives.
    fn ask_picker(&mut self, step: PickerStep, method: &str, params: Value) {
        if let Some(before) = self.picker_ask.take() {
            self.bus.forget_reply(before.id);
        }
        let page = self.page();
        let (id, payload) = self
            .bus
            .encode_command(Some(&self.session_id), method, params);
        let reply = self.bus.write_awaiting_reply(id, payload.as_bytes(), false);
        self.picker_ask = reply.ok().map(|reply| PickerAsk {
            step,
            id,
            reply,
            since: Instant::now(),
            page,
        });
    }

    fn call_picker(&mut self, step: PickerStep, world: i64, arguments: &str) {
        let call = json!({
            "contextId": world, "expression": format!("({PICKER_JS})({arguments})"),
            "awaitPromise": true, "returnByValue": true,
        });
        self.ask_picker(step, "Runtime.evaluate", call);
    }

    pub(super) fn read_page_picker(&mut self) {
        let known = self.audio.top_frame_id.clone();
        if let Some(frame) = known.or_else(|| self.fetch_top_frame_id().ok()) {
            let world = json!({ "frameId": frame, "worldName": ISOLATED_WORLD });
            self.find_frame_id = Some(frame);
            self.ask_picker(PickerStep::World, "Page.createIsolatedWorld", world);
        }
    }

    pub(super) fn answer_page_picker(&mut self, chosen: Option<&Value>) {
        if let Some(world) = self.find_world_id {
            let ask = if chosen.is_some() { "choose" } else { "close" };
            let arguments = format!("'{ask}', {}", json!(chosen));
            self.call_picker(PickerStep::Answer, world, &arguments);
        }
    }

    fn picker_reply(&mut self) -> Option<(PickerAsk, Value)> {
        let ask = self.picker_ask.take()?;
        let reply = match ask.reply.try_recv() {
            Err(TryRecvError::Empty) if ask.since.elapsed() < IO_TIMEOUT => {
                self.picker_ask = Some(ask);
                return None;
            }
            reply => reply.ok().and_then(Result::ok).unwrap_or_default(),
        };
        self.bus.forget_reply(ask.id);
        if ask.step == PickerStep::World
            && let Some(world) = reply["executionContextId"].as_i64()
        {
            self.find_world_id = Some(world);
            self.call_picker(PickerStep::Read, world, "'read'");
            return None;
        }
        let value = reply["result"]["value"].clone();
        Some((ask, value))
    }

    fn close_field(&mut self) -> Result<Option<FrameSnapshot>, CdpError> {
        let escape = KeyInputSpec {
            key: "escape".to_owned(),
            text: None,
            modifiers: 0,
        };
        dispatch_key(self, &escape)
    }
}

impl WorkerCtx {
    pub(super) fn follow_picker(&self, s: &mut ChromiumSession) -> bool {
        let has_moved = s.picker_page.as_ref().is_some_and(|at| *at != s.page());
        if has_moved && s.picker_ask.is_none() {
            s.read_page_picker();
        }
        match s.picker_reply() {
            Some((ask, is_open)) if ask.step == PickerStep::Answer => {
                self.optional_frame(if is_open == true {
                    s.close_field()
                } else {
                    finish_input(s, 40)
                })
            }
            Some((ask, found)) => {
                let picker = PagePicker::parse(&found);
                if picker.is_some() || s.picker_page.is_some() {
                    s.picker_page = picker.is_some().then_some(ask.page);
                    self.ok(|b| b.page_picker = Some(picker));
                }
                true
            }
            None => true,
        }
    }
}

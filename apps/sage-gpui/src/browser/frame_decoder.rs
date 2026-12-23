use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use gpui::SvgRenderer;

use super::cdp_wire::lock;
use super::chromium::FrameSnapshot;
use super::live_frame::LiveFrame;
use super::warm_start::WorkerOutbox;

pub(super) type NavMeta = (String, String, bool, bool, bool);

#[derive(Default)]
struct Slot {
    next: Option<FrameSnapshot>,
    meta: NavMeta,
    epoch: u64,
    closed: bool,
}

pub(super) struct FrameDecoder(Arc<(Mutex<Slot>, Condvar)>);

impl FrameDecoder {
    pub(super) fn spawn(
        svg: SvgRenderer,
        out: WorkerOutbox,
        is_sandbox: bool,
    ) -> std::io::Result<Self> {
        let shared = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let slot = shared.clone();
        thread::Builder::new()
            .name("sage-browser-frames".to_owned())
            .spawn(move || {
                while let Some((snap, epoch)) = wait_for_next(&slot) {
                    let mut decoded = LiveFrame::decode(snap, is_sandbox, &svg);
                    out.push(|b| {
                        let slot = lock(&slot.0);
                        if slot.epoch != epoch {
                            return;
                        }
                        if let Ok(frame) = &mut decoded {
                            (
                                frame.title,
                                frame.url,
                                frame.can_go_back,
                                frame.can_go_forward,
                                frame.is_error_page,
                            ) = slot.meta.clone();
                        }
                        b.put_frame(0, decoded, false);
                    });
                }
            })?;
        Ok(Self(shared))
    }

    pub(super) fn submit(&self, snap: FrameSnapshot) {
        let mut slot = lock(&self.0.0);
        slot.meta = (
            snap.title.clone(),
            snap.url.clone(),
            snap.can_go_back,
            snap.can_go_forward,
            snap.is_error_page,
        );
        slot.next = Some(snap);
        drop(slot);
        self.0.1.notify_one();
    }

    pub(super) fn update_meta(&self, meta: NavMeta) {
        lock(&self.0.0).meta = meta;
    }

    pub(super) fn discard_pending(&self) {
        let mut slot = lock(&self.0.0);
        (slot.next, slot.epoch) = (None, slot.epoch + 1);
    }
}

impl Drop for FrameDecoder {
    fn drop(&mut self) {
        lock(&self.0.0).closed = true;
        self.0.1.notify_one();
    }
}

fn wait_for_next((slot, ready): &(Mutex<Slot>, Condvar)) -> Option<(FrameSnapshot, u64)> {
    let mut slot = ready
        .wait_while(lock(slot), |s| s.next.is_none() && !s.closed)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.closed {
        return None;
    }
    let epoch = slot.epoch;
    slot.next.take().map(|snap| (snap, epoch))
}

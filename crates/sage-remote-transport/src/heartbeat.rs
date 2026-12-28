//! Decides when to ask a silent connection for a sign of life, and when it counts as lost.

use std::time::{Duration, Instant};

use sage_host_protocol::frame::{IDLE_PING_INTERVAL_MS, PING_TIMEOUT_MS, WireFrame};

pub(crate) const UNANSWERED_PROBE: Duration = Duration::from_secs(1);
const CHECK_LIMIT: Duration = Duration::from_secs(3);

pub(crate) struct Heartbeat {
    heard_at: Instant,
    asked: Option<(u64, Instant)>,
    waiting_since: Option<Instant>,
    answer_by: Option<Instant>,
    nonce: u64,
}

impl Heartbeat {
    pub(crate) fn new() -> Self {
        Self {
            heard_at: Instant::now(),
            asked: None,
            waiting_since: None,
            answer_by: None,
            nonce: 0,
        }
    }

    pub(crate) fn probe(&mut self) -> WireFrame {
        self.nonce += 1;
        self.asked = Some((self.nonce, Instant::now()));
        WireFrame::Ping { nonce: self.nonce }
    }

    pub(crate) fn check_now(&mut self) -> WireFrame {
        self.answer_by = Some(Instant::now() + CHECK_LIMIT);
        self.probe()
    }

    pub(crate) fn request_sent(&mut self) {
        self.waiting_since.get_or_insert_with(Instant::now);
    }

    pub(crate) fn heard(&mut self, frame: &WireFrame) -> Option<Duration> {
        self.heard_at = Instant::now();
        self.waiting_since = None;
        self.answer_by = None;
        let (asked, at) = self.asked?;
        matches!(frame, WireFrame::Pong { nonce } if *nonce == asked).then(|| at.elapsed())
    }

    fn lost_at(&self) -> Instant {
        let silent = self.heard_at + Duration::from_millis(PING_TIMEOUT_MS);
        self.answer_by.map_or(silent, |by| by.min(silent))
    }

    pub(crate) fn is_lost(&self) -> bool {
        Instant::now() >= self.lost_at()
    }

    pub(crate) fn due(&self, is_waiting: bool) -> Instant {
        let pause = if is_waiting {
            UNANSWERED_PROBE
        } else {
            Duration::from_millis(IDLE_PING_INTERVAL_MS)
        };
        let asked_at = self.asked.map(|(_, at)| at);
        let quiet_since = [asked_at, self.waiting_since].into_iter().flatten();
        let next_probe = quiet_since.fold(self.heard_at, Instant::max) + pause;
        next_probe.min(self.lost_at())
    }
}

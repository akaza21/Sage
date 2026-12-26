use sage_acp_protocol::intent::user_input::UserInputRequest;

impl super::PiTranslator {
    pub(crate) fn question_now(&self) -> std::time::Instant {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(clock) = &self.question_clock {
            return *clock.lock().expect("question clock");
        }
        std::time::Instant::now()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingUiRequest {
    pub id: String,
    pub form: Option<Box<UserInputRequest>>,
    pub received_at: std::time::Instant,
    pub timeout_ms: Option<u64>,
    pub digest: [u8; 32],
}

impl PendingUiRequest {
    pub(crate) fn deadline(&self) -> Option<std::time::Instant> {
        self.received_at
            .checked_add(std::time::Duration::from_millis(self.timeout_ms?))
    }
    pub(crate) fn remaining_ms(&self, now: std::time::Instant) -> Option<u64> {
        let deadline = self.deadline()?;
        let remaining = deadline.saturating_duration_since(now);
        Some(u64::try_from(remaining.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX))
    }
}

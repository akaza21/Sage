use std::time::Duration;

use crate::BrowserFailure;

use super::snapshot::DocumentStamp;

pub(crate) const INTERNAL_REQUEST_BYTES: usize = 16_384;

pub fn admit_request(method: &str, params: &str) -> Result<(), BrowserFailure> {
    if method.len() > 128 || params.len() > INTERNAL_REQUEST_BYTES {
        return Err(BrowserFailure::Capacity);
    }
    Ok(())
}

pub(crate) fn parse<'a, R: serde::Deserialize<'a>>(response: &'a str) -> Result<R, BrowserFailure> {
    serde_json::from_str(response).map_err(|_| BrowserFailure::Unavailable)
}

pub struct Settled {
    pub url: String,
    pub navigation_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OopifSession {
    pub session_id: String,
    pub target_id: String,
    pub parent_session_id: Option<String>,
}

pub trait CdpTransport {
    fn screenshot_scale(&self, _timeout: Duration) -> Result<f64, BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }

    fn call(
        &self,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure>;

    fn raw(
        &self,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        self.call(method, params, max_result_bytes, timeout)
    }

    fn release_raw_objects(&self) {
        let _ = self.observe(
            "Runtime.releaseObjectGroup",
            &crate::developer::release_params(),
            4096,
            Duration::from_secs(2),
        );
    }

    fn observe(
        &self,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure>;

    fn observe_session(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: &str,
        max_result_bytes: usize,
        timeout: Duration,
    ) -> Result<String, BrowserFailure> {
        match session_id {
            None | Some("") => self.observe(method, params, max_result_bytes, timeout),
            Some(_) => Err(BrowserFailure::Unavailable),
        }
    }

    fn oopif_sessions(&self) -> Vec<OopifSession> {
        Vec::new()
    }

    fn probe_oopifs(&self, _timeout: Duration) -> Result<Vec<OopifSession>, BrowserFailure> {
        Ok(Vec::new())
    }

    fn finish_oopif_probe(&self, _sessions: &[OopifSession], _timeout: Duration) {}

    fn set_oopif_auto_attach(&self, _enable: bool, _timeout: Duration) {}

    fn stamp(&self) -> Result<DocumentStamp, BrowserFailure>;

    fn issued(&self) -> bool;

    fn stopped(&self) -> bool {
        false
    }

    fn annotating(&self) -> bool {
        false
    }

    fn unless_annotating(&self, steps: &mut dyn FnMut()) {
        if !self.annotating() {
            steps();
        }
    }

    fn settled(&self, before: DocumentStamp) -> Result<Option<Settled>, BrowserFailure>;
}

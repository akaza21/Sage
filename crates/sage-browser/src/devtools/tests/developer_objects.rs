use super::*;
use crate::developer::{DEVELOPER_OBJECT_GROUP, EVALUATE_TIMEOUT_MS};

#[derive(Clone, Default)]
struct RecordingPort {
    raw: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    held: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
    weak: Arc<Mutex<std::sync::Weak<Vec<u8>>>>,
    fail: Option<BrowserFailure>,
}

impl DevtoolsPort for RecordingPort {
    fn snapshot(&mut self) -> Result<(DocumentStamp, Vec<NativeNode>), BrowserFailure> {
        Err(BrowserFailure::Unavailable)
    }
    fn raw(&mut self, method: &str, params: &str) -> Result<String, BrowserFailure> {
        let payload = Arc::new(vec![7; 1024]);
        *self.weak.lock().unwrap() = Arc::downgrade(&payload);
        *self.held.lock().unwrap() = Some(payload);
        self.raw
            .lock()
            .unwrap()
            .push((method.into(), serde_json::from_str(params).unwrap()));
        match self.fail {
            Some(failure) => Err(failure),
            None => Ok(r#"{"result":{"type":"number","value":2}}"#.into()),
        }
    }
    fn release_developer_objects(&mut self) {
        self.held.lock().unwrap().take();
    }
}

fn evaluate(port: &RecordingPort, timeout: Option<u64>) -> Result<BrowserResult, BrowserFailure> {
    let mut params = serde_json::Map::new();
    params.insert("expression".into(), "new ArrayBuffer(8)".into());
    if let Some(timeout) = timeout {
        params.insert("timeout".into(), timeout.into());
    }
    let mut capability = DevtoolsCapability::new(scope(), port.clone());
    capability.perform(&request(BrowserCommand::Cdp {
        method: "Runtime.evaluate".into(),
        params,
    }))
}

#[test]
fn an_evaluation_is_bounded_and_its_objects_are_released_whatever_happens() {
    for fail in [
        None,
        Some(BrowserFailure::Denied),
        Some(BrowserFailure::OutcomeUnknown),
        Some(BrowserFailure::Capacity),
        Some(BrowserFailure::Unavailable),
    ] {
        for (asked, sent) in [
            (None, EVALUATE_TIMEOUT_MS),
            (Some(100), 100),
            (Some(EVALUATE_TIMEOUT_MS * 40), EVALUATE_TIMEOUT_MS),
        ] {
            let port = RecordingPort {
                fail,
                ..RecordingPort::default()
            };
            let outcome = evaluate(&port, asked);
            assert_eq!(outcome.is_ok(), fail.is_none(), "{fail:?}");
            let raw = port.raw.lock().unwrap();
            assert_eq!(raw.len(), 1);
            assert_eq!(raw[0].0, "Runtime.evaluate");
            assert_eq!(raw[0].1["returnByValue"], false);
            assert_eq!(raw[0].1["objectGroup"], DEVELOPER_OBJECT_GROUP);
            assert_eq!(raw[0].1["timeout"], sent, "{asked:?}");
            assert!(port.weak.lock().unwrap().upgrade().is_none(), "{fail:?}");
        }
    }
}

pub mod agent_marker;
pub mod annotate_helpers;
pub mod chromium;
pub mod core_cases;
pub mod developer;
pub mod device;
pub mod isolation;
pub mod select_cases;
pub mod site;
pub mod wire;

use std::time::Duration;

use serde_json::Value;

pub use chromium::Chromium;
pub(crate) use site::PageLookup;
pub use site::Site;

use crate::devtools::{capability::DevtoolsCapability, cdp_port::CdpPort, transport::CdpTransport};
use crate::{
    BrowserAction, BrowserCommand, BrowserFailure, BrowserRequest, BrowserResult, BrowserScope,
    ElementHandle, SnapshotNode, ViewportRegion, WaitCondition, dispatch,
};

pub(crate) const PASSWORD_CANARY: &str = "CANARY-PW-5f1e9c";
pub(crate) const CSRF_CANARY: &str = "CANARY-CSRF-a83d27";

pub struct Lane {
    pub site: Site,
    pub capability: DevtoolsCapability<CdpPort<Chromium>>,
    pub scope: BrowserScope,
    pub transcript: Vec<String>,
}

impl Lane {
    pub fn open_with(path: &str, launch: fn() -> Chromium, lookup: PageLookup) -> Self {
        let scope = BrowserScope {
            session_id: "cdp-lane".into(),
            tab_id: 1,
        };
        let mut lane = Self {
            site: Site::start(lookup),
            capability: DevtoolsCapability::new(scope.clone(), CdpPort::new(launch())),
            scope,
            transcript: Vec::new(),
        };
        lane.navigate(path);
        lane
    }

    pub fn run(&mut self, command: BrowserCommand) -> Result<BrowserResult, BrowserFailure> {
        let request = BrowserRequest {
            scope: self.scope.clone(),
            command,
        };
        self.capability.port_mut().transport.begin_dispatch();
        let response = dispatch(&mut self.capability, request);
        self.transcript.push(match &response {
            Ok(response) => serde_json::to_string(response).expect("response JSON"),
            Err(failure) => format!("{failure:?}"),
        });
        response.map(|response| response.result)
    }

    pub fn navigate(&mut self, path: &str) -> u64 {
        let url = self.site.url(path);
        match self.run(BrowserCommand::Navigate { url: url.clone() }) {
            Ok(BrowserResult::Navigate {
                url: settled,
                navigation_epoch,
            }) => {
                assert_eq!(settled, url);
                navigation_epoch
            }
            other => panic!("navigate to {path}: {other:?}"),
        }
    }

    pub fn snapshot(&mut self) -> (u64, String, Vec<SnapshotNode>) {
        match self.run(BrowserCommand::SnapshotPage {}) {
            Ok(BrowserResult::SnapshotPage {
                navigation_epoch,
                text,
                nodes,
            }) => (navigation_epoch, text, nodes),
            other => panic!("snapshot: {other:?}"),
        }
    }

    pub fn act(&mut self, action: BrowserAction) -> Result<BrowserResult, BrowserFailure> {
        self.run(BrowserCommand::Act { action })
    }

    pub fn wait_text(&mut self, text: &str, timeout_ms: u32) -> bool {
        match self.run(BrowserCommand::WaitFor {
            condition: WaitCondition::Text { text: text.into() },
            timeout_ms,
        }) {
            Ok(BrowserResult::WaitFor { matched }) => matched,
            other => panic!("wait for {text:?}: {other:?}"),
        }
    }

    pub fn screenshot(
        &mut self,
        region: Option<ViewportRegion>,
    ) -> Result<BrowserResult, BrowserFailure> {
        self.run(BrowserCommand::Screenshot { region })
    }

    pub fn evaluate(&mut self, expression: &str) -> Value {
        let params = serde_json::json!({"expression": expression, "returnByValue": true});
        let result = self
            .capability
            .port_mut()
            .transport
            .observe(
                "Runtime.evaluate",
                &params.to_string(),
                65_536,
                Duration::from_secs(5),
            )
            .expect("evaluate");
        serde_json::from_str::<Value>(&result).expect("evaluate result")["result"]["value"].clone()
    }

    pub(crate) fn assert_never_leaked(&self, secrets: &[&str]) {
        for entry in &self.transcript {
            for secret in secrets {
                assert!(!entry.contains(secret), "{secret} leaked into {entry}");
            }
        }
    }
}

pub fn handle(nodes: &[SnapshotNode], role: &str, name: &str) -> ElementHandle {
    nodes
        .iter()
        .find(|node| node.role == role && node.name.contains(name))
        .unwrap_or_else(|| panic!("no {role} named {name:?} in {nodes:?}"))
        .handle
        .clone()
}

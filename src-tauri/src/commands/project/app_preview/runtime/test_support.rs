use std::{fs, net::TcpStream};

use super::{
    discovery::{PreviewDiscoveryRequest, PreviewScriptName, PreviewTargetRef},
    lifecycle,
};
use sage_acp_protocol::contract::{
    ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageRootId,
};

const SERVER: &str = r#"const http = require("http");
const server = http.createServer((_, response) => response.end());
server.listen(0, "127.0.0.1", () => console.log(`http://127.0.0.1:${server.address().port}`));
"#;

pub(crate) struct ServingPreview {
    target: PreviewTargetRef,
    port: u16,
    _root: sage_test_support::temp_dir::TestTempDir,
}

impl ServingPreview {
    pub(crate) fn start(transition_epoch: u64) -> Self {
        let root = sage_test_support::temp_dir::TestTempDir::new("sage-preview-epoch");
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"dev":"node server.js"}}"#,
        )
        .unwrap();
        fs::write(root.join("server.js"), SERVER).unwrap();
        let target = PreviewTargetRef {
            project_id: SageProjectId::parse(format!("project-preview-{}", uuid::Uuid::new_v4()))
                .unwrap(),
            project_generation: ProjectGeneration::new(transition_epoch).unwrap(),
            expected_transition_epoch: transition_epoch,
            chat_id: SageChatId::parse("chat-preview").unwrap(),
            session_id: SageAgentSessionId::parse("session-preview").unwrap(),
            runtime_epoch: RuntimeEpoch::new(3).unwrap(),
            root_id: SageRootId::parse("root-preview").unwrap(),
            script_name: PreviewScriptName::Dev,
        };
        let request = PreviewDiscoveryRequest {
            project_id: target.project_id.clone(),
            project_generation: target.project_generation,
            expected_transition_epoch: transition_epoch,
            chat_id: target.chat_id.clone(),
            session_id: target.session_id.clone(),
            runtime_epoch: target.runtime_epoch,
        };
        lifecycle::replace_discovered(&request, vec![(target.clone(), root.to_path_buf())]);
        lifecycle::begin_start(&target, &|_| Ok(())).unwrap();
        let reservation = lifecycle::reserve_start(target.clone()).unwrap();
        lifecycle::mark_waiting_for_origin(&target, &|_| Ok(())).unwrap();
        let started = lifecycle::finish_start(reservation, &|_| Ok(())).unwrap();
        let port = started
            .origin
            .rsplit(':')
            .next()
            .and_then(|port| port.trim_end_matches('/').parse().ok())
            .expect("Preview origin carries a loopback port");
        Self {
            target,
            port,
            _root: root,
        }
    }

    pub(crate) fn is_serving(&self) -> bool {
        let owned = lifecycle::test_owned_child_count() == 1;
        let listening = TcpStream::connect(("127.0.0.1", self.port)).is_ok();
        assert_eq!(
            owned, listening,
            "registry ownership and the child's listener must agree"
        );
        listening
    }
}

impl Drop for ServingPreview {
    fn drop(&mut self) {
        if lifecycle::test_owned_child_count() != 0 {
            let _ = lifecycle::stop(&self.target);
        }
    }
}

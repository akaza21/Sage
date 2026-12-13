use super::*;

pub static PROCESS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn discovered(version: &str) -> (sage_acp_core::PiLaunchDiscovery, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("sage-pi-admission-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("cli.js");
    let node = root.join("node.exe");
    std::fs::write(&entry, b"console.log('pi')\n").unwrap();
    std::fs::write(&node, b"synthetic node").unwrap();
    let digest = |path: &std::path::PathBuf| sage_acp_core::sha256_file(path).unwrap();
    (
        sage_acp_core::PiLaunchDiscovery::Present(Box::new(sage_acp_core::DiscoveredPiLaunch {
            entrypoint_sha256: digest(&entry),
            node_sha256: digest(&node),
            entrypoint_path: entry,
            package_version: version.into(),
            node_engine: ">=20.6.0".into(),
            node_path: node,
            node_version: "22.18.0".into(),
        })),
        root,
    )
}

struct TitleAuthority;
impl crate::PiLaunch for TitleAuthority {
    fn launch_spec(
        &mut self,
        _: RuntimeEpoch,
    ) -> Result<sage_acp_core::LaunchSpec, sage_acp_core::AdapterRuntimeError> {
        Err(sage_acp_core::AdapterRuntimeError::LaunchUnavailable)
    }
    fn revalidate_title(&self) -> Result<(), sage_acp_core::AdapterRuntimeError> {
        Ok(())
    }
}

pub fn title_runtime(
    epoch: RuntimeEpoch,
    session: SageAgentSessionId,
    command: std::process::Command,
) -> PiRuntime {
    let mut runtime = PiRuntime::fixture(epoch, session).with_launch(TitleAuthority);
    runtime.title_launch = Some(crate::title_launch::TitleLaunch::fixture(command));
    runtime.available_models = vec![crate::ModelSummary {
        provider: "fixture".into(),
        id: "same-model".into(),
        name: "Fixture".into(),
        context_window: None,
        reasoning: false,
        effort_levels: None,
    }];
    runtime.current_model = Some("fixture:same-model".into());
    runtime
}

pub fn ready_keeping_models(runtime: &mut PiRuntime) {
    let models = runtime.available_models.clone();
    let model = runtime.current_model.clone();
    ready(runtime);
    runtime.available_models = models;
    runtime.current_model = model;
}

pub fn title_finished(runtime: &PiRuntime) -> bool {
    runtime.title_request.as_ref().unwrap().tree_is_empty()
}

pub fn turn_active(runtime: &PiRuntime) -> bool {
    runtime.active_turn.is_some()
}
